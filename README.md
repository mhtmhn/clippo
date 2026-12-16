# Clippo

A clipboard manager for the GNOME desktop, written in Rust and GTK4. Press <kbd>Ctrl</kbd> + <kbd>`</kbd> to open history at your pointer. Find something you copied yesterday, paste a sequence of snippets in order, or drag a screenshot straight into another app.

[Download Clippo](https://github.com/mhtmhn/clippo/releases/latest) · [Installation](#install) · [Usage guide](#use-clippo) · [Build from source](#build-from-source)

![Two real Clippo windows. On the left, a dark history view shows a landscape image, text and a file group. On the right, a light view filters for “field” and selects two matches.](docs/images/history-and-search.jpg)

*History and filtered multi-selection in Ubuntu’s dark and light Yaru themes.*

## Install

The prebuilt release targets **Ubuntu 24.04 LTS, GNOME Shell 46, x86-64**. The GNOME extension handles clipboard capture, the global shortcut and pointer placement. The archive includes both the extension and the app. Installation is per user.

1. Download **`clippo-0.2.0-ubuntu-24.04-x86_64.tar.gz`** and **`SHA256SUMS`** from the [v0.2.0 release](https://github.com/mhtmhn/clippo/releases/tag/v0.2.0).
2. Open a terminal in the folder containing both files and run the following commands as your desktop user.

   ```sh
   sha256sum --check SHA256SUMS &&
     tar -xzf clippo-0.2.0-ubuntu-24.04-x86_64.tar.gz &&
     cd clippo-0.2.0-ubuntu-24.04-x86_64 &&
     ./scripts/install
   ```

3. **Sign out and back in** so GNOME discovers the extension. Copy some text, then press <kbd>Ctrl</kbd> + <kbd>`</kbd> (backtick) to see your first clip.

The installer puts the executable in `~/.local/bin` and adds Clippo to your applications menu. To update, run the installer from the newer archive and sign in again. Your history carries over.

## Use Clippo

### Find and paste

1. Place the cursor in the app where you want to paste, then open Clippo.
2. Start typing to search text, file names and paths. For images, try a format such as `png` or a width such as `1920`. Use <kbd>↑</kbd> and <kbd>↓</kbd> to move through results.
3. **Double-click** a clip to use it immediately in a detected text field, GNOME Terminal or VS Code. To prepare a paste for later, press **Enter** and use your destination’s Paste command.

The checked **Current clipboard** row shows what will paste next. Pick a different clip and the check follows it. The history rows keep their positions, which makes it easier to work through several snippets in sequence.

### Drag images, files and folders

- **Export an image.** Grab its thumbnail or the grip at the right edge of its row. Drop it onto the desktop, into Files, or into a Claude Code or Codex prompt that accepts image attachments.
- **Copy a file group.** In Files, select files or folders and copy them. Choose that clip in Clippo, then paste into another folder. Clippo keeps references to the original paths, so those paths need to remain available.
- **Work with several clips.** Shift-click a range, Ctrl-click individual rows, or drag across row labels to select. Drag a selected thumbnail or grip to export the group. Press Enter on several text clips to copy them together with a newline between entries.
- **Move the popup.** Drag its title bar and release it where you want to work. The popup stays open. Dropping a clip inside the popup also keeps it open.

### Trash and restore

Press **Delete** to send selected history entries to Clippo Trash. Open the trash-can button, select the entries, and click **Restore** to return them to their original positions. **Shift+Delete** permanently removes selected entries. Trashing a file or folder clip only removes its history reference. The original stays on disk.

<img src="docs/images/trash.jpg" width="325" alt="Clippo Trash showing two example clips, with one selected and the Restore button in the footer.">

### Keyboard reference

| Action | Shortcut |
| --- | --- |
| Open or hide the popup | <kbd>Ctrl</kbd> + <kbd>`</kbd> |
| Navigate or extend a selection | <kbd>↑</kbd> / <kbd>↓</kbd> or hold <kbd>Shift</kbd> |
| Copy selected clips and close | <kbd>Enter</kbd> or <kbd>Ctrl</kbd> + <kbd>C</kbd> |
| Move selected entries to Trash | <kbd>Delete</kbd> |
| Restore selected entries in Trash | <kbd>Enter</kbd> |
| Permanently delete selected entries | <kbd>Shift</kbd> + <kbd>Delete</kbd> |
| Dismiss the popup | <kbd>Esc</kbd> |

## Appearance and storage

Clippo uses your GTK theme, font and accent. When you open the popup it reads the transparency setting from the default GNOME Terminal profile. The search field has a denser translucent fill so text stays legible.

Clippo keeps up to **300 entries** within a **128 MiB content budget** shared by History and Trash. Repeat copies reuse the saved payload. SQLite stores text, file references and thumbnails. Original image bytes are stored once alongside the database. Storage lives in `${XDG_DATA_HOME:-~/.local/share}/clippo`. History is local and unencrypted. Capture pauses on the lock screen and skips clipboard owners advertising recognized password-manager hints.

```sh
~/.local/bin/clippo --version
~/.local/bin/clippo stats
```

## Troubleshooting and removal

- **The shortcut does nothing.** Run `gnome-shell --version` and `gnome-extensions info clippo@local`. On GNOME 46 the extension should report `ACTIVE`. After the first sign-in, use `gnome-extensions enable clippo@local` if needed. Check Settings → Keyboard for another action bound to Ctrl + backtick.
- **The popup opens with an empty history.** Copy a new item after enabling the extension. Toggle capture with `gnome-extensions disable clippo@local` and `gnome-extensions enable clippo@local`.
- **A double-click selected a clip but the destination did not paste.** Focus the destination again and use its Paste command. In GNOME Terminal, the usual text-paste shortcut is Ctrl + Shift + V.

To uninstall while keeping your history, run the following commands and sign out and back in. To erase all saved history and Trash as well, run `~/.local/bin/clippo clear` **before** uninstalling.

```sh
gnome-extensions uninstall clippo@local
rm -f -- "$HOME/.local/bin/clippo" "${XDG_DATA_HOME:-$HOME/.local/share}/applications/io.github.clippo.Clippo.desktop"
```

## Build from source

On Ubuntu 24.04 GNOME, install a current stable Rust toolchain with Cargo, then run the commands below to install the headers and build the checked-in lockfile. [Get Rust](https://rustup.rs/).

```sh
sudo apt install git build-essential pkg-config libgtk-4-dev
git clone https://github.com/mhtmhn/clippo.git
cd clippo
./scripts/install
```

## Contributing

Bug reports and pull requests are welcome. For a desktop integration issue, include your Ubuntu and GNOME Shell versions, whether the session uses Wayland or X11, the source and destination apps, and a small example you can share. [Open an issue](https://github.com/mhtmhn/clippo/issues).

```sh
cargo fmt --check
cargo clippy --release --all-targets --locked -- -D warnings
cargo test --release --locked
```

Maintainers can run `./scripts/package-release` on Ubuntu 24.04 x86-64 to produce the archive and checksum in `dist/`. Pushing a tag that matches the Cargo version (for example `v0.2.0`) runs the installer smoke test and publishes the downloads through GitHub Actions.

## License

Clippo is released under the [MIT License](LICENSE). The binary archive includes third-party dependency notices.
