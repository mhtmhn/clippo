use crate::store::{self, Edit, Item, Store};
use crate::transfer;
use anyhow::{Context, Result};
use gtk::{gdk, gio, glib, pango, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
    time::Duration,
};
use tempfile::TempDir;

const APP_ID: &str = "io.github.clippo.Clippo";

pub fn run() -> Result<()> {
    let db = Store::open(store::data_dir()?)?;
    let app = gtk::Application::builder().application_id(APP_ID).build();
    let db = RefCell::new(Some(db));
    let popup: RefCell<Option<Rc<Popup>>> = RefCell::new(None);
    app.connect_activate(move |app| {
        let mut slot = popup.borrow_mut();
        let p = slot.get_or_insert_with(|| Popup::new(app, db.take().unwrap()));
        if p.window.is_visible() {
            p.window.set_visible(false);
        } else {
            p.trash.set_active(false);
            p.update_appearance();
            p.refresh(true);
            p.had_toplevel_focus.set(false);
            p.window.present();
            p.search.grab_focus();
            p.search.select_region(0, -1);
        }
    });
    let code = app.run_with_args(&["clippo"]);
    anyhow::ensure!(code == glib::ExitCode::SUCCESS, "GTK exited with {code:?}");
    Ok(())
}

struct Popup {
    css: gtk::CssProvider,
    title: gtk::Label,
    window: gtk::ApplicationWindow,
    search: gtk::SearchEntry,
    list: gtk::ListView,
    model: gio::ListStore,
    selection: gtk::MultiSelection,
    store: RefCell<Store>,
    current: gtk::Box,
    current_name: gtk::Label,
    current_item: RefCell<Vec<Rc<Item>>>,
    trash: gtk::ToggleButton,
    restore: gtk::Button,
    restore_slot: gtk::Stack,
    empty: gtk::Label,
    count: gtk::Label,
    status: gtk::Label,
    displayed_query: RefCell<String>,
    had_toplevel_focus: Cell<bool>,
    dragging: Cell<bool>,
    internal_drop: Cell<bool>,
    cursor: Cell<u32>,
    anchor: Cell<u32>,
    exports: RefCell<Option<TempDir>>,
}

impl Popup {
    fn new(app: &gtk::Application, db: Store) -> Rc<Self> {
        let css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().expect("GTK display"),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Clippo")
            .default_width(420)
            .default_height(440)
            .decorated(false)
            .resizable(false)
            .hide_on_close(true)
            .build();
        window.add_css_class("clippo");
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.add_css_class("panel");
        window.set_child(Some(&panel));
        panel.set_overflow(gtk::Overflow::Hidden);
        let header = gtk::HeaderBar::new();
        header.set_decoration_layout(Some(":close"));
        let title = label("Clippo", "title");
        header.set_title_widget(Some(&title));
        header.pack_start(&gtk::Image::from_icon_name("edit-paste-symbolic"));
        let count = label("", "dim-label");
        let trash = gtk::ToggleButton::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Show Clippo Trash")
            .build();
        trash.add_css_class("flat");
        header.pack_end(&trash);
        panel.append(&header);
        let surface = gtk::Box::new(gtk::Orientation::Vertical, 0);
        surface.add_css_class("surface");
        surface.set_vexpand(true);
        panel.append(&surface);
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search history")
            .build();
        search.add_css_class("search");
        search.set_search_delay(45);
        search.set_key_capture_widget(Some(&window));
        surface.append(&search);
        let current = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        current.add_css_class("current");
        current.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        current.append(&label("Current clipboard", "meta"));
        let current_name = label("", "headline");
        current_name.set_hexpand(true);
        current_name.set_max_width_chars(24);
        current_name.set_ellipsize(pango::EllipsizeMode::End);
        current.append(&current_name);
        surface.append(&current);
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::MultiSelection::new(Some(model.clone()));
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory.clone()));
        list.set_enable_rubberband(true);
        list.set_single_click_activate(false);
        list.add_css_class("history");
        let empty = label("", "empty");
        empty.set_halign(gtk::Align::Center);
        empty.set_valign(gtk::Align::Start);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroll));
        empty.set_can_target(false);
        overlay.add_overlay(&empty);
        surface.append(&overlay);
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.add_css_class("footer");
        let status = label("", "hint");
        status.set_hexpand(true);
        status.set_single_line_mode(true);
        status.set_ellipsize(pango::EllipsizeMode::End);
        footer.append(&count);
        footer.append(&status);
        let restore = gtk::Button::with_label("Restore");
        // Size both pages to the native button, including at larger text scales.
        let restore_slot = gtk::Stack::builder()
            .hhomogeneous(true)
            .vhomogeneous(true)
            .build();
        restore_slot.add_named(
            &gtk::Box::new(gtk::Orientation::Horizontal, 0),
            Some("history"),
        );
        restore_slot.add_named(&restore, Some("trash"));
        footer.append(&restore_slot);
        footer.append(&label("Esc  Close", "hint"));
        surface.append(&footer);
        let p = Rc::new(Self {
            css,
            title,
            window,
            search,
            list,
            model,
            selection,
            store: RefCell::new(db),
            current,
            current_name,
            current_item: RefCell::default(),
            trash,
            restore,
            restore_slot,
            empty,
            count,
            status,
            displayed_query: RefCell::default(),
            had_toplevel_focus: Cell::new(false),
            dragging: Cell::new(false),
            internal_drop: Cell::new(false),
            cursor: Cell::new(0),
            anchor: Cell::new(0),
            exports: RefCell::default(),
        });
        let weak = Rc::downgrade(&p);
        factory.connect_bind(move |_, object| {
            let li = object.downcast_ref::<gtk::ListItem>().unwrap();
            if let (Some(p), Some(item)) = (
                weak.upgrade(),
                li.item().and_downcast::<glib::BoxedAnyObject>(),
            ) {
                li.set_child(Some(&p.row(&item.borrow::<Rc<Item>>())));
            }
        });
        factory.connect_unbind(|_, o| {
            o.downcast_ref::<gtk::ListItem>()
                .unwrap()
                .set_child(gtk::Widget::NONE)
        });
        p.connect();
        p
    }

    fn update_appearance(&self) {
        let opacity = terminal_opacity().unwrap_or(0.60);
        self.css.load_from_string(
            &include_str!("style.css")
                .replace("BODY_ALPHA", &format!("{opacity:.2}"))
                .replace("HEADER_ALPHA", if opacity >= 1.0 { "1" } else { "0.50" }),
        );
    }
    fn item(&self, pos: u32) -> Option<Rc<Item>> {
        let value = self
            .model
            .item(pos)?
            .downcast::<glib::BoxedAnyObject>()
            .ok()?;
        let item = value.borrow::<Rc<Item>>().clone();
        Some(item)
    }
    fn selected(&self) -> Vec<Rc<Item>> {
        (0..self.model.n_items())
            .filter(|i| self.selection.is_selected(*i))
            .filter_map(|i| self.item(i))
            .collect()
    }
    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.search.connect_search_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.refresh(false)
            }
        });
        let weak = Rc::downgrade(self);
        self.trash.connect_toggled(move |_| {
            if let Some(p) = weak.upgrade() {
                p.search.set_text("");
                p.refresh(false);
                p.search.grab_focus();
            }
        });
        let weak = Rc::downgrade(self);
        self.restore.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.edit(Edit::Restore);
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_activate(move |_, pos| {
            if let Some(p) = weak.upgrade() {
                if p.trash.is_active() {
                    p.selection.select_item(pos, true);
                    p.edit(Edit::Restore);
                } else if let Some(item) = p.item(pos) {
                    p.copy(&[item], true);
                }
            }
        });
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                if let Some(p) = weak.upgrade() {
                    p.copy(&p.current_item.borrow(), true);
                }
            }
        });
        self.current.add_controller(click);
        let weak = Rc::downgrade(self);
        self.selection.connect_selection_changed(move |s, _, _| {
            if let Some(p) = weak.upgrade() {
                let selected = s.selection();
                if selected.size() == 1 {
                    p.cursor.set(selected.minimum());
                    p.anchor.set(selected.minimum());
                }
                p.hint();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(p) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            if matches!(
                key,
                gdk::Key::Return
                    | gdk::Key::KP_Enter
                    | gdk::Key::Delete
                    | gdk::Key::Up
                    | gdk::Key::Down
            ) && p.displayed_query.borrow().as_str() != p.search.text().as_str()
            {
                p.refresh(false);
            }
            match key {
                gdk::Key::Escape => p.window.set_visible(false),
                gdk::Key::Return | gdk::Key::KP_Enter if !p.trash.has_focus() => {
                    if p.trash.is_active() {
                        p.edit(Edit::Restore);
                    } else {
                        p.copy(&p.selected(), false);
                    }
                }
                gdk::Key::Delete => {
                    if shift {
                        p.edit(Edit::Delete);
                    } else if !p.trash.is_active() {
                        p.edit(Edit::Trash);
                    }
                }
                gdk::Key::c
                    if ctrl
                        && !p.trash.is_active()
                        && (!p.search_focused() || p.search.selection_bounds().is_none()) =>
                {
                    p.copy(&p.selected(), false);
                }
                gdk::Key::a if ctrl && (p.search.text().is_empty() || !p.search_focused()) => {
                    p.selection.select_all();
                }
                gdk::Key::Up | gdk::Key::Down if !ctrl => p.navigate(key == gdk::Key::Down, shift),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
        let accept = gtk::DropTargetAsync::new(
            Some(gdk::ContentFormats::new(&[transfer::INTERNAL_DRAG])),
            gdk::DragAction::COPY,
        );
        let weak = Rc::downgrade(self);
        accept.set_propagation_phase(gtk::PropagationPhase::Capture);
        accept.connect_accept(move |_, drop| {
            weak.upgrade().is_some_and(|p| p.dragging.get())
                && drop.formats().contain_mime_type(transfer::INTERNAL_DRAG)
        });
        let weak = Rc::downgrade(self);
        accept.connect_drop(move |_, drop, _, _| {
            let Some(p) = weak.upgrade() else {
                return false;
            };
            p.internal_drop.set(true);
            drop.finish(gdk::DragAction::COPY);
            true
        });
        self.window.add_controller(accept);
        let weak = Rc::downgrade(self);
        self.window.connect_realize(move |w| {
            let Some(toplevel) = w.surface().and_downcast::<gdk::Toplevel>() else {
                return;
            };
            // A title-bar move temporarily takes keyboard focus while the toplevel stays active.
            let weak = weak.clone();
            toplevel.connect_state_notify(move |toplevel| {
                let focused = toplevel.state().contains(gdk::ToplevelState::FOCUSED);
                let Some(p) = weak.upgrade() else { return };
                if p.window.is_mapped()
                    && p.had_toplevel_focus.replace(focused)
                    && !focused
                    && !p.dragging.get()
                {
                    p.window.set_visible(false);
                }
            });
        });
        let timer: RefCell<Option<glib::SourceId>> = RefCell::default();
        let weak = Rc::downgrade(self);
        self.window.connect_visible_notify(move |w| {
            if let Some(id) = timer.take() {
                id.remove();
            }
            if !w.is_visible() {
                return;
            }
            let weak = weak.clone();
            let mut version = weak.upgrade().and_then(|p| p.store.borrow().version().ok());
            timer.replace(Some(glib::timeout_add_local(
                Duration::from_millis(350),
                move || {
                    let Some(p) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let next = p.store.borrow().version().ok();
                    if next != version && !p.dragging.get() {
                        p.refresh(true);
                        version = next;
                    }
                    glib::ControlFlow::Continue
                },
            )));
        });
    }

    fn search_focused(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window)
            .is_some_and(|widget| widget == self.search || widget.is_ancestor(&self.search))
    }

    fn navigate(&self, down: bool, extend: bool) {
        let n = self.model.n_items();
        if n == 0 {
            return;
        }
        let old = self.cursor.get().min(n - 1);
        let pos = if down {
            (old + 1).min(n - 1)
        } else {
            old.saturating_sub(1)
        };
        if extend {
            let anchor = self.anchor.get().min(n - 1);
            self.selection
                .select_range(pos.min(anchor), pos.abs_diff(anchor) + 1, true);
        } else {
            self.selection.select_item(pos, true);
            self.anchor.set(pos);
        }
        self.cursor.set(pos);
        self.list.scroll_to(pos, gtk::ListScrollFlags::NONE, None);
    }
    fn error(&self, e: anyhow::Error) {
        self.status.set_text(&e.to_string());
        self.status.set_tooltip_text(Some(&format!("{e:#}")));
    }
    fn hint(&self) {
        let n = self.selection.selection().size();
        let msg = if n > 1 {
            format!("{n} selected")
        } else if self.trash.is_active() {
            "Shift+Delete  Erase".into()
        } else {
            "Enter  Copy".into()
        };
        self.status.set_text(&msg);
        self.restore.set_sensitive(n > 0);
        self.status.set_tooltip_text(Some("Drag across row labels to select. Drag a thumbnail or grip to export. Double-click to paste."));
    }
    fn refresh(&self, preserve: bool) {
        let selected: HashSet<_> = if preserve {
            self.selected().into_iter().map(|i| i.id).collect()
        } else {
            HashSet::new()
        };
        let query = self.search.text();
        let trash = self.trash.is_active();
        let db = self.store.borrow();
        let items = match db.search(&query, usize::from(u16::MAX), trash) {
            Ok(it) => it,
            Err(e) => {
                self.error(e);
                return;
            }
        };
        let current = db.current_items().unwrap_or_default();
        if let Some(first) = current.first() {
            self.current_name.set_text(&if current.len() == 1 {
                summary(first)
            } else {
                format!("{} clips · {}", current.len(), summary(first))
            });
            self.current.set_tooltip_text(Some(&first.title));
        }
        self.current.set_visible(!current.is_empty() && !trash);
        self.current_item
            .replace(current.into_iter().map(Rc::new).collect());
        self.title
            .set_text(if trash { "Clippo Trash" } else { "Clippo" });
        self.restore_slot
            .set_visible_child_name(if trash { "trash" } else { "history" });
        self.trash.set_tooltip_text(Some(if trash {
            "Return to history"
        } else {
            "Show Clippo Trash"
        }));
        self.search.set_placeholder_text(Some(if trash {
            "Search Trash"
        } else {
            "Search history"
        }));
        self.empty.set_visible(items.is_empty());
        self.empty.set_text(if !query.is_empty() {
            "No matching clips"
        } else if trash {
            "Trash is empty"
        } else {
            "Copy text, images, or files to start your history."
        });
        let count = if trash {
            Some(items.len())
        } else {
            db.stats().ok().map(|p| p.0)
        };
        if let Some(n) = count {
            self.count
                .set_text(&format!("{n} {}", if n == 1 { "clip" } else { "clips" }));
        }
        drop(db);
        self.displayed_query.replace(query.to_string());
        let bits = gtk::Bitset::new_empty();
        let objects: Vec<_> = items
            .into_iter()
            .enumerate()
            .map(|(n, i)| {
                if selected.contains(&i.id) {
                    bits.add(n as u32);
                }
                glib::BoxedAnyObject::new(Rc::new(i))
            })
            .collect();
        self.model.splice(0, self.model.n_items(), &objects);
        if !objects.is_empty() {
            if bits.is_empty() {
                bits.add(if preserve {
                    self.cursor.get().min(objects.len() as u32 - 1)
                } else {
                    0
                });
            }
            self.selection
                .set_selection(&bits, &gtk::Bitset::new_range(0, objects.len() as u32));
            if !preserve {
                self.list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
        }
        self.hint();
    }
    fn edit(&self, action: Edit) {
        let ids: Vec<_> = self.selected().iter().map(|i| i.id).collect();
        if ids.is_empty() {
            return;
        }
        let result = self.store.borrow_mut().edit(&ids, action);
        if let Err(e) = result {
            self.error(e);
        } else {
            self.refresh(true);
        }
    }

    fn row(self: &Rc<Self>, item: &Rc<Item>) -> gtk::Box {
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let tile = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        tile.add_css_class("tile");
        tile.set_size_request(54, 40);
        let thumb = item
            .thumbnail
            .as_ref()
            .and_then(|b| gdk::Texture::from_bytes(&glib::Bytes::from(b.as_slice())).ok());
        if let Some(tex) = &thumb {
            let picture = gtk::Picture::for_paintable(tex);
            picture.set_content_fit(gtk::ContentFit::Contain);
            picture.set_can_shrink(true);
            let frame = gtk::ScrolledWindow::builder()
                .width_request(54)
                .height_request(40)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .child(&picture)
                .build();
            tile.append(&frame);
        } else {
            let glyph = gtk::Image::from_icon_name(if item.mime == "text/uri-list" {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            });
            glyph.set_hexpand(true);
            tile.append(&glyph);
        }
        tile.set_hexpand(false);
        content.append(&tile);
        let labels = gtk::Box::new(gtk::Orientation::Vertical, 3);
        labels.set_valign(gtk::Align::Center);
        labels.set_hexpand(true);
        let head = label(&summary(item), "headline");
        head.set_max_width_chars(28);
        head.set_ellipsize(pango::EllipsizeMode::End);
        labels.append(&head);
        let time = glib::DateTime::from_unix_local(item.seen / 1_000_000)
            .ok()
            .and_then(|t| t.format("%b %e · %H:%M").ok())
            .unwrap_or_default();
        let ty = if item.filename.is_some() {
            format!("{} KiB", (item.bytes + 1023) / 1024)
        } else if item.mime == "text/uri-list" {
            "Files".into()
        } else {
            "Text".into()
        };
        labels.append(&label(&format!("{ty}  ·  {time}"), "meta"));
        content.append(&labels);
        if !self.trash.is_active() {
            let grip = gtk::Image::from_icon_name("list-drag-handle-symbolic");
            grip.add_css_class("handle");
            grip.set_size_request(22, -1);
            content.append(&grip);
            for widget in [tile.upcast::<gtk::Widget>(), grip.upcast()] {
                widget.set_tooltip_text(Some("Drag selected clips to another application"));
                let source = gtk::DragSource::new();
                source.set_actions(gdk::DragAction::COPY);
                let weak = Rc::downgrade(self);
                let id = item.id;
                source.connect_prepare(move |_, _, _| {
                    let p = weak.upgrade()?;
                    let result = p.prepare_drag(id);
                    match result {
                        Ok(v) => Some(v),
                        Err(e) => {
                            p.error(e);
                            None
                        }
                    }
                });
                let weak = Rc::downgrade(self);
                let icon = thumb.clone();
                source.connect_drag_begin(move |src, _| {
                    if let Some(p) = weak.upgrade() {
                        p.dragging.set(true);
                        p.internal_drop.set(false);
                    }
                    if let Some(tex) = &icon {
                        src.set_icon(Some(tex), 4, 4);
                    }
                });
                let weak = Rc::downgrade(self);
                source.connect_drag_end(move |_, drag, _| {
                    if let Some(p) = weak.upgrade() {
                        p.dragging.set(false);
                        if !p.internal_drop.get() && !drag.selected_action().is_empty() {
                            p.window.set_visible(false);
                        }
                    }
                });
                widget.add_controller(source);
            }
        }
        content
    }

    fn prepare_drag(&self, id: i64) -> Result<gdk::ContentProvider> {
        let mut items = self.selected();
        if !items.iter().any(|i| i.id == id) {
            let pos = (0..self.model.n_items())
                .find(|p| self.item(*p).is_some_and(|i| i.id == id))
                .context("Clip expired")?;
            self.selection.select_item(pos, true);
            items = self.selected();
        }
        self.group_provider(&items, true)
    }

    fn group_provider(&self, items: &[Rc<Item>], drag: bool) -> Result<gdk::ContentProvider> {
        let mut exports = self.exports.borrow_mut();
        if exports.is_none() {
            *exports = Some(
                tempfile::Builder::new()
                    .prefix("clippo-drag-")
                    .tempdir_in(glib::user_runtime_dir())?,
            );
        }
        let refs: Vec<_> = items.iter().map(Rc::as_ref).collect();
        transfer::group(
            &self.store.borrow(),
            &refs,
            exports.as_ref().unwrap().path(),
            drag,
        )
    }
    fn copy(&self, items: &[Rc<Item>], paste: bool) {
        if items.is_empty() {
            return;
        }
        let result: Result<()> = (|| {
            let (provider, mime) = if let [item] = items {
                (
                    transfer::clipboard(&self.store.borrow(), item)?,
                    item.mime.as_str(),
                )
            } else {
                (
                    self.group_provider(items, false)?,
                    if items.iter().all(|i| i.mime == "text/plain") {
                        "text/plain"
                    } else {
                        "text/uri-list"
                    },
                )
            };
            self.window.clipboard().set_content(Some(&provider))?;
            let ids: Vec<_> = items.iter().map(|i| i.id).collect();
            self.store.borrow_mut().select_group(&ids, store::now())?;
            if paste {
                let conn = self
                    .window
                    .application()
                    .and_then(|a| a.dbus_connection())
                    .context("Session bus unavailable")?;
                conn.emit_signal(
                    None,
                    "/io/github/clippo/Clippo",
                    "io.github.clippo.Clippo",
                    "PasteRequested",
                    Some(&(mime,).to_variant()),
                )?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => self.window.set_visible(false),
            Err(e) => self.error(e),
        }
    }
}
fn summary(item: &Item) -> String {
    let s = item.title.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        "Whitespace".into()
    } else {
        s
    }
}
fn label(text: &str, class: &str) -> gtk::Label {
    let w = gtk::Label::new(Some(text));
    w.set_xalign(0.0);
    w.add_css_class(class);
    w
}

fn terminal_opacity() -> Option<f64> {
    let source = gio::SettingsSchemaSource::default()?;
    let profiles = source.lookup("org.gnome.Terminal.ProfilesList", true)?;
    let id = gio::Settings::new_full(&profiles, gio::SettingsBackend::NONE, None).string("default");
    if id.is_empty() || id.contains('/') {
        return None;
    }
    let schema = source.lookup("org.gnome.Terminal.Legacy.Profile", true)?;
    if !schema.has_key("use-transparent-background")
        || !schema.has_key("background-transparency-percent")
    {
        return None;
    }
    let path = format!("/org/gnome/terminal/legacy/profiles:/:{id}/");
    let profile = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, Some(&path));
    Some(if profile.boolean("use-transparent-background") {
        1.0 - f64::from(profile.int("background-transparency-percent").clamp(0, 100)) / 100.0
    } else {
        1.0
    })
}
