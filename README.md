<p align="center">
  <img src="assets/reticle.svg" width="96" alt="Reticle logo">
</p>

<h1 align="center">Reticle</h1>

Fast, lightweight, local-first screenshot, annotation, OCR, and pinned preview tool for Linux (Wayland) and Windows.

![Reticle with an arrow, a text label, a box and a censor bar on a selected region](screenshots/annotate.png)

## Features

- **Smart snapping**: hover and click to snap to app windows and inner UI boxes (settings panels, cards, dialogs, split panes); scroll to cycle nested layers, hold `Alt` to bypass, or press `S` to toggle snapping.
- **Region & pixel precision**: instant RAM capture before opening the overlay, dual-contrast corner brackets, 8 resize handles, rule-of-thirds guides, 1px arrow-key nudge, and pixel magnifier loupe with `#RRGGBB` readout.
- **Vector annotations**: non-destructive Arrow, Rectangle, Highlight, Pixelate and Blur (both get stronger with a larger area; use Censor for secrets), Censor (solid black bars that can't be reversed), Numbered Callout, Freehand Pen, and Text tools with undo/redo, drag-to-move, `Shift`-constrain, and optional rounded frame/shadow styling.
- **Offline OCR**: read text locally via `libtesseract` or `tesseract` CLI (with dark-mode auto-inversion and upscaling), then fix any mistakes in a box next to the selection and copy all of it or just a part.
- **Pinned floating previews**: pop any crop out as a borderless, always-on-top preview window with drag, zoom, opacity controls, copy, save, and OCR.
- **Screen recording (Linux)**: record a region or a whole monitor as MP4 or GIF through the desktop portal and PipeWire, with a small Stop bar outside the recorded area. No sound.
- **Command after saving**: run your own command on every saved screenshot and recording, for example to upload it or send it to your phone.
- **Smooth UI**: hardware-accelerated rendering with refresh-rate-independent sliding animations and zero idle CPU usage.

## Install

Download from [Releases](https://github.com/novakr12/reticle/releases):

- **Debian / Ubuntu**: `sudo apt install ./reticle_<version>_amd64.deb`
- **Linux tarball**: extract `reticle-<version>-x86_64-linux.tar.gz` and install `usr/`
- **Fedora (COPR) & Arch (AUR)**: see [`packaging/README.md`](packaging/README.md)
- **Windows**: run `reticle-<version>-x86_64-setup.exe` or extract `reticle-<version>-x86_64-portable.zip`
- **Cargo**: `cargo install --path . --force`

## Quick Setup

Bind hotkeys in your Wayland compositor:

```text
Print       -> reticle
Shift+Print -> reticle --full --copy
Ctrl+Print  -> reticle --full --save
Super+Print -> reticle --record
```

`--full --copy` and `--full --save` show a notification when they are done.

For floating window rules, match app ID `io.github.novakr12.ReticlePin` for pinned previews.

Run `reticle --help` for all CLI flags (`--region`, `--full`, `--copy`, `--save [PATH]`, `--file <PATH>`, `--pin <PATH>`, `--delay <MS>`, `--record`, `--gif`).

## Recording

`reticle --record` opens the overlay: select an area and press `Enter`. Run it again, or press **Stop** on the bar, to finish. When you record a whole monitor there is no room next to the area, so the bar is visible in the recording. While you record part of the screen, a red outline marks the area; it stays outside the picture. Add `--gif` for a GIF, or `--full` to record a whole monitor. The first time, your desktop asks which monitor to share.

Recording needs GStreamer (`gst-launch-1.0`) with its PipeWire plugin and an H.264 encoder (`nvh264enc`, `x264enc` or `openh264enc`, tried in that order). GIFs also need `ffmpeg`. Recordings are saved in the screenshots folder. Click the notification to open it.

Two buttons on the bottom bar let you pick the quality (Low, Medium, High) and the frame rate (30, 60 or 120 fps) before starting. Click to switch; your choice is remembered and is also used by `--full`. They are saved as `record_quality` (`"low"`, `"medium"`, `"high"`) and `record_fps` in `~/.config/reticle/config.json`. For GIFs, the quality also sets the size and frame rate.

## Command after saving

Set `after_save` in `~/.config/reticle/config.json`. It runs after every saved screenshot and recording, but not after copying. `{file}` is replaced with the saved file:

```json
{ "after_save": ["dropline", "send", "{file}"] }
```

## Shortcuts

| Keys | Action |
| --- | --- |
| `Click` / `Drag` | Snap hovered box / draw custom region |
| `Scroll` / `Alt` / `S` | Cycle nested boxes / bypass snap / toggle snap |
| `1`–`9`, `0` / `V A R H P B N F T C` | Select tool |
| `Shift` (while dragging) | Square crop/rect or 45° angle snap |
| `G` | Toggle rounded frame, padding & drop shadow |
| `O` / `Ctrl+O` | Read text with offline OCR, then edit and copy it (`Ctrl+C`) |
| `Ctrl+R` / `Ctrl+G` | Record the selection, or the full screen if nothing is selected, as MP4 / GIF (Linux) |
| `Ctrl+P` | Pin crop as floating always-on-top preview |
| `X` | Copy hovered pixel `#HEX` color |
| `Ctrl+A` / `Arrow` / `Shift+Arrow` | Select full screen / nudge crop 1px or 10px |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / Redo |
| `Delete` / `Backspace` | Delete selected annotation |
| `Enter` / `Ctrl+C` | Copy PNG to clipboard and exit |
| `Ctrl+S` | Save PNG to `~/Pictures/Screenshots/` |
| `Right-click` | Cancel drag, deselect, go back to Select, reset crop |
| `Esc` | Exit (press twice if you have edits you did not copy or save) |

## Build from source

Requires Rust (edition 2024):

```bash
cargo build --release --locked
cargo test --workspace
```

## License

[AGPL-3.0-or-later](LICENSE)
