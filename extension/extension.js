import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const FORMATS = ['x-special/gnome-copied-files', 'application/x-gnome-copied-files', 'image/png', 'image/jpeg', 'image/webp', 'text/uri-list', 'text/plain;charset=utf-8', 'UTF8_STRING', 'text/plain'];
const SKIP = ['x-kde-passwordManagerHint', 'application/x-keepassxc', 'application/x-kde-passwordmanagerhint'];
const APP_ID = 'io.github.clippo.Clippo';
const CLIPBOARD = Meta.SelectionType.SELECTION_CLIPBOARD;

export default class ClippoExtension extends Extension {
    enable() {
        this._binary = GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'clippo']);
        this._transfers = new Set();
        this._position = null;
        this._pasteTarget = null;
        this._lastWindow = global.display.focus_window;
        this._pasteTimer = 0;
        this._focusSignal = global.display.connect('notify::focus-window', () => {
            const win = global.display.focus_window;
            if (win && !this._isClippo(win))
                this._lastWindow = win;
        });
        this._pasteSignal = Gio.DBus.session.signal_subscribe(APP_ID, APP_ID, 'PasteRequested',
            '/io/github/clippo/Clippo', null, Gio.DBusSignalFlags.NONE, (_bus, _sender, _path, _iface, _signal, args) => {
                this._requestPaste(args.deepUnpack()[0]);
            });
        this._selection = global.display.get_selection();
        this._changed = this._selection.connect('owner-changed', (_selection, type, owner) => {
            if (type !== CLIPBOARD || Main.sessionMode.isLocked)
                return;
            if (owner)
                this._capture();
            else
                this._forget(GLib.get_real_time());
        });
        this._mapped = global.window_manager.connect('map', (_wm, actor) => {
            const win = actor.meta_window;
            if (!this._isClippo(win))
                return;
            if (!this._position) {
                this._pasteTarget = this._lastWindow;
                this._terminalInput = false;
                this._hadTextFocus = false;
            }
            const [x, y, monitor] = this._position ?? this._pointer();
            this._position = null;
            if (win.get_monitor() !== monitor)
                win.move_to_monitor(monitor);
            const area = Main.layoutManager.getWorkAreaForMonitor(monitor);
            const rect = win.get_frame_rect();
            const left = Math.max(area.x, Math.min(x + 8, area.x + area.width - rect.width));
            const top = Math.max(area.y, Math.min(y + 8, area.y + area.height - rect.height));
            win.move_frame(true, left, top);
            Main.activateWindow(win);
        });
        Main.wm.addKeybinding('toggle-history', this.getSettings(), Meta.KeyBindingFlags.NONE,
            Shell.ActionMode.NORMAL, () => {
                this._position = this._pointer();
                const focus = global.display.focus_window;
                this._pasteTarget = focus && !this._isClippo(focus) ? focus : null;
                this._hadTextFocus = Boolean(Main.inputMethod.currentFocus);
                this._terminalInput = Main.inputMethod.content_purpose === Clutter.InputContentPurpose.TERMINAL;
                try {
                    Gio.Subprocess.new([this._binary], Gio.SubprocessFlags.NONE);
                } catch (err) {
                    console.error('Clippo could not open the popup', err);
                }
            });
        this._capture();
    }

    _isClippo(win) {
        return win?.get_gtk_application_id() === APP_ID || win?.get_wm_class() === APP_ID;
    }

    _requestPaste(mime) {
        const target = this._pasteTarget;
        this._pasteTarget = null;
        if (!target || !target.get_workspace() || Main.sessionMode.isLocked)
            return;
        const focus = global.display.focus_window;
        if (focus && focus !== target && !this._isClippo(focus))
            return;
        if (this._pasteTimer)
            GLib.Source.remove(this._pasteTimer);
        const app = Shell.WindowTracker.get_default().get_window_app(target);
        const appId = [app?.get_id(), target.get_gtk_application_id(), target.get_wm_class()].join(' ');
        const terminal = this._terminalInput || /terminal|ptyxis|tilix|konsole|kitty|alacritty|wezterm|ghostty|xterm/i.test(appId);
        const codeEditor = /(?:^|[ .])(?:code(?:-oss|-insiders)?|vscodium|codium)(?:[ .]|$)/i.test(appId);
        let activated = false;
        let ticks = 0;
        this._pasteTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 25, () => {
            const current = global.display.focus_window;
            if (!Main.sessionMode.isLocked && target.get_workspace() && ticks++ < 20) {
                if (current === target) {
                    // Native Wayland text inputs report focus through the input method.
                    // Terminals and Electron code editors can implement their own input.
                    if (!terminal && !codeEditor && !this._hadTextFocus && !Main.inputMethod.currentFocus)
                        return GLib.SOURCE_CONTINUE;
                    const seat = Clutter.get_default_backend().get_default_seat();
                    this._keyboard ??= seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
                    const keys = [Clutter.KEY_Control_L];
                    if (terminal && !mime.startsWith('image/'))
                        keys.push(Clutter.KEY_Shift_L);
                    keys.push(Clutter.KEY_v);
                    for (const key of keys)
                        this._keyboard.notify_keyval(GLib.get_monotonic_time(), key, Clutter.KeyState.PRESSED);
                    for (const key of keys.reverse())
                        this._keyboard.notify_keyval(GLib.get_monotonic_time(), key, Clutter.KeyState.RELEASED);
                } else if (!current || this._isClippo(current)) {
                    if (!activated) {
                        Main.activateWindow(target, global.get_current_time());
                        activated = true;
                    }
                    return GLib.SOURCE_CONTINUE;
                }
            }
            this._pasteTimer = 0;
            return GLib.SOURCE_REMOVE;
        });
    }

    _forget(timestamp) {
        Gio.Subprocess.new([this._binary, 'forget-current', String(timestamp)], Gio.SubprocessFlags.NONE);
    }

    _pointer() {
        const [x, y] = global.get_pointer();
        return [x, y, global.display.get_current_monitor()];
    }

    _capture() {
        const offered = St.Clipboard.get_default().get_mimetypes(St.ClipboardType.CLIPBOARD) ?? [];
        if (offered.includes('application/x-clippo-restored'))
            return;
        const timestamp = GLib.get_real_time().toString();
        if (SKIP.some(type => offered.includes(type))) {
            this._forget(timestamp);
            return;
        }
        const mime = FORMATS.find(type => offered.some(s => s.toLowerCase() === type.toLowerCase()));
        if (!mime) {
            this._forget(timestamp);
            return;
        }
        const wireType = offered.find(s => s.toLowerCase() === mime.toLowerCase());
        const limit = (mime.startsWith('image/') ? 24 : 1) * 1024 * 1024;
        const output = Gio.MemoryOutputStream.new_resizable();
        const cancel = new Gio.Cancellable();
        const transfers = this._transfers;
        // Bound outstanding transfers even if a clipboard owner stalls.
        if (transfers.size >= 3) {
            const oldest = transfers.values().next().value;
            oldest.cancel();
            transfers.delete(oldest);
        }
        transfers.add(cancel);
        let deadline = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 15, () => {
            deadline = 0;
            cancel.cancel();
            return GLib.SOURCE_REMOVE;
        });
        const finish = () => {
            if (deadline)
                GLib.Source.remove(deadline);
            transfers.delete(cancel);
        };
        this._selection.transfer_async(CLIPBOARD, wireType, limit + 1, output, cancel, (selection, result) => {
            try {
                selection.transfer_finish(result);
                output.close(null);
                if (cancel.is_cancelled() || !output.get_data_size() || output.get_data_size() > limit) {
                    this._forget(timestamp);
                    finish();
                    return;
                }
                const proc = Gio.Subprocess.new([this._binary, 'capture', mime, timestamp], Gio.SubprocessFlags.STDIN_PIPE);
                proc.communicate_async(output.steal_as_bytes(), cancel, (child, res) => {
                    try {
                        child.communicate_finish(res);
                        if (!child.get_successful())
                            console.warn('Clippo skipped an unreadable clipboard item');
                    } catch (err) {
                        if (!cancel.is_cancelled())
                            console.debug('Clippo capture failed', err.message);
                    } finally {
                        finish();
                    }
                });
            } catch (err) {
                if (!cancel.is_cancelled())
                    console.debug('Clippo clipboard transfer ended', err.message);
                finish();
            }
        });
    }

    disable() {
        Main.wm.removeKeybinding('toggle-history');
        Gio.DBus.session.signal_unsubscribe(this._pasteSignal);
        global.display.disconnect(this._focusSignal);
        if (this._pasteTimer)
            GLib.Source.remove(this._pasteTimer);
        this._pasteTimer = 0;
        this._keyboard = null;
        this._pasteTarget = null;
        this._lastWindow = null;
        this._selection.disconnect(this._changed);
        global.window_manager.disconnect(this._mapped);
        for (const cancel of this._transfers)
            cancel.cancel();
        this._transfers.clear();
        this._selection = null;
        this._position = null;
    }
}
