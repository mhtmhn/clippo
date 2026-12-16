use crate::store::{Item, Store};
use anyhow::{Context, Result};
use gtk::{gdk, gio, glib, prelude::*};
use std::{fs, path::Path};

pub const RESTORED: &str = "application/x-clippo-restored";
pub const INTERNAL_DRAG: &str = "application/x-clippo-drag";

fn bytes(mime: &str, data: Vec<u8>) -> gdk::ContentProvider {
    gdk::ContentProvider::for_bytes(mime, &glib::Bytes::from_owned(data))
}

fn file_providers(files: &[gio::File]) -> Vec<gdk::ContentProvider> {
    let uris: Vec<_> = files.iter().map(|f| f.uri()).collect();
    let uris: Vec<_> = uris.iter().map(|s| s.as_str()).collect();
    vec![
        gdk::ContentProvider::for_value(&gdk::FileList::from_array(files).to_value()),
        bytes(
            "x-special/gnome-copied-files",
            format!("copy\n{}", uris.join("\n")).into_bytes(),
        ),
        bytes(
            "text/uri-list",
            format!("{}\r\n", uris.join("\r\n")).into_bytes(),
        ),
    ]
}

fn references(store: &Store, item: &Item) -> Result<Vec<gio::File>> {
    Ok(store
        .text(item.id)?
        .lines()
        .map(gio::File::for_uri)
        .collect())
}

fn path_text(files: &[gio::File]) -> String {
    files
        .iter()
        .map(|file| {
            file.path()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.uri().to_string())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn image_bytes(store: &Store, name: &str) -> Result<glib::Bytes> {
    Ok(glib::Bytes::from_owned(
        fs::read(store.image_path(name)).context("Saved image is unavailable")?,
    ))
}

pub fn clipboard(store: &Store, item: &Item) -> Result<gdk::ContentProvider> {
    let mut out = if let Some(name) = &item.filename {
        let data = image_bytes(store, name)?;
        let texture = match gdk::Texture::from_bytes(&data) {
            Ok(t) => t,
            Err(_) => {
                let rgba = image::load_from_memory(data.as_ref())?.into_rgba8();
                let (w, h) = rgba.dimensions();
                gdk::MemoryTexture::new(
                    w as i32,
                    h as i32,
                    gdk::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(rgba.into_raw()),
                    w as usize * 4,
                )
                .upcast()
            }
        };
        vec![
            gdk::ContentProvider::for_bytes(&item.mime, &data),
            gdk::ContentProvider::for_value(&texture.to_value()),
        ]
    } else if item.mime == "text/uri-list" {
        let files = references(store, item)?;
        let mut out = file_providers(&files);
        out.push(gdk::ContentProvider::for_value(
            &path_text(&files).to_value(),
        ));
        out
    } else {
        vec![gdk::ContentProvider::for_value(
            &store.text(item.id)?.to_value(),
        )]
    };
    out.push(bytes(RESTORED, b"1".to_vec()));
    Ok(gdk::ContentProvider::new_union(&out))
}

pub fn group(
    store: &Store,
    items: &[&Item],
    exports: &Path,
    drag: bool,
) -> Result<gdk::ContentProvider> {
    let mut files = Vec::new();
    let mut texts = Vec::new();
    let export_text = drag || items.iter().any(|item| item.mime != "text/plain");
    for item in items {
        if item.mime == "text/plain" {
            let text = store.text(item.id)?;
            if export_text {
                let file = exports.join(format!("clippo-{}.txt", item.id));
                fs::write(&file, &text)?;
                files.push(gio::File::for_path(file));
            }
            texts.push(text);
        } else {
            let refs = if let Some(name) = &item.filename {
                vec![gio::File::for_path(store.image_path(name))]
            } else {
                references(store, item)?
            };
            texts.push(path_text(&refs));
            files.extend(refs);
        }
    }
    let mut seen = std::collections::HashSet::new();
    files.retain(|file| seen.insert(file.uri()));
    let mut out = if files.is_empty() {
        Vec::new()
    } else {
        file_providers(&files)
    };
    if let [item] = items {
        if let Some(name) = &item.filename {
            out.push(gdk::ContentProvider::for_bytes(
                &item.mime,
                &image_bytes(store, name)?,
            ));
        }
    }
    out.push(gdk::ContentProvider::for_value(
        &texts.join("\n").to_value(),
    ));
    out.push(bytes(
        if drag { INTERNAL_DRAG } else { RESTORED },
        b"1".to_vec(),
    ));
    Ok(gdk::ContentProvider::new_union(&out))
}
