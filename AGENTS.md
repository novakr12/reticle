# AGENTS.md

Architecture map for **Reticle** — a fast, local-first screenshot/annotation tool
(Wayland + Windows) built on `iced` 0.14.

## Workspace layout

- `core/` (`reticle-core`, lib) — platform-agnostic logic: capture, annotations, rendering, config.
- `src/` (`reticle`, bin) — iced GUI shell and CLI entry point. Nothing here may be
  required by the library; `core/` must stay free of iced/UI dependencies.

## Key modules

| Module | Role |
| --- | --- |
| `core/src/config.rs` | `Config` load/save (`config.json`), save dir, OCR lang sanitizing. |
| `core/src/ocr.rs` | Tesseract invocation; `preprocess_for_ocr` (luma, auto-invert, 2× upscale, quiet border). |
| `core/src/annotations.rs` | `Annotation`/`Document`/`ToolKind` model — the serializable edit state. |
| `core/src/render.rs` | Flattens a `Document` onto an `RgbaFrame` for export (`ExportStyle`). |
| `core/src/capture.rs`, `portal.rs`, `record.rs` | Screen capture, xdg-desktop-portal, MP4/GIF recording. |
| `src/canvas.rs` | iced canvas widget: crop chrome, shape drawing, hit-testing (`draw.rs`, `input.rs`). |
| `src/app.rs` | `App` state machine: `Message` handlers (`handlers.rs`), `view.rs`, platform window glue. |
| `src/pin.rs` | Always-on-top pinned preview window (its own iced application). |
| `packaging/` | `deb/`, `linux/` (tarball, desktop, metainfo), `rpm/`, `aur/`, `windows/` (Inno Setup). |

## Core invariants

- **Version sync**: bumping the version means updating `Cargo.toml`, `core/Cargo.toml`,
  `Cargo.lock`, and every packaging manifest together (`packaging/rpm/reticle.spec`,
  `packaging/aur/reticle/PKGBUILD` + `.SRCINFO`, `packaging/windows/reticle.iss`,
  `packaging/linux/io.github.novakr12.Reticle.metainfo.xml`). CI greps these against
  `Cargo.toml`.
- **Locked, warning-free builds**: always use `--locked`; clippy runs with `-D warnings`
  over `--workspace --all-targets`. CI fails on any warning or `Cargo.lock` drift.
- **`Cargo.lock` is committed** and must never be regenerated as a side effect of a PR.
- File writes go through `reticle_core::write_file_atomic`; user files stay user-only readable.
- Linux-only features (`recorder`, layer-shell, portal) are `cfg(target_os = "linux")` gated;
  Windows builds must keep compiling.

## Verify

```bash
make check   # cargo fmt --all + clippy --locked -D warnings + cargo test --workspace --locked
```
