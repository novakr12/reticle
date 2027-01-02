%global debug_package %{nil}
%global _lto_cflags %{nil}

Name:           reticle
Version:        0.1.19
Release:        1%{?dist}
Summary:        Fast screenshot, annotation, OCR, and pinned preview tool

License:        AGPL-3.0-or-later
URL:            https://github.com/novakr12/reticle
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.zst

ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  pkgconf-pkg-config
BuildRequires:  libxkbcommon-devel
BuildRequires:  desktop-file-utils
BuildRequires:  zstd

Requires:       hicolor-icon-theme
Requires:       libX11
Requires:       libX11-xcb
Requires:       libXcursor
Requires:       libXi
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       libwayland-client
Recommends:     wl-clipboard
Recommends:     tesseract-libs
Recommends:     tesseract-langpack-eng
Recommends:     gstreamer1
Recommends:     gstreamer1-plugins-good
Recommends:     gstreamer1-plugins-bad-free
Recommends:     gstreamer1-plugin-openh264
Recommends:     pipewire-gstreamer
Recommends:     curl
Suggests:       ffmpeg-free

%description
Reticle is a lightweight, local-first screenshot and annotation tool built in
Rust with iced and tiny-skia. Capture regions or full screens with smart window
and inner UI box snapping, annotate with non-destructive vector tools, extract
text offline with OCR, and pin crops as always-on-top floating previews.

%prep
%autosetup -n %{name}-%{version}
rm -rf ../cargo-vendor ../cargo-home
tar --zstd -xf %{SOURCE1} -C ..
mkdir -p ../cargo-home
cat > ../cargo-home/config.toml << EOF
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "$(cd ../cargo-vendor && pwd)"
EOF

%build
unset CFLAGS CXXFLAGS LDFLAGS
export CARGO_HOME="$(cd ../cargo-home && pwd)"
export CARGO_NET_OFFLINE=true
cargo build --release --locked --offline

%install
install -Dm755 target/release/reticle \
  %{buildroot}%{_bindir}/reticle
install -Dm644 packaging/linux/io.github.novakr12.Reticle.desktop \
  %{buildroot}%{_datadir}/applications/io.github.novakr12.Reticle.desktop
install -Dm644 packaging/linux/io.github.novakr12.Reticle.metainfo.xml \
  %{buildroot}%{_datadir}/metainfo/io.github.novakr12.Reticle.metainfo.xml
install -Dm644 assets/reticle.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.novakr12.Reticle.svg

%check
desktop-file-validate \
  %{buildroot}%{_datadir}/applications/io.github.novakr12.Reticle.desktop

%files
%license LICENSE
%doc README.md
%{_bindir}/reticle
%{_datadir}/applications/io.github.novakr12.Reticle.desktop
%{_datadir}/metainfo/io.github.novakr12.Reticle.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.novakr12.Reticle.svg

%changelog
* Sat Jan 02 2027 novakr12 <novakr12@users.noreply.github.com> - 0.1.19-1
- Bug fixes and reliability improvements for region detection, OCR, screen recording, annotations, and HiDPI pins

* Wed Dec 30 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.18-1
- Keep the resolution badge outside the selection and auto-hide it on hover when inside

* Mon Dec 28 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.17-1
- Add --color picker mode, --repeat / Shift+R last region, remembered tool, and configurable OCR language

* Sun Dec 27 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.16-1
- Saved screenshots, pinned images and settings can only be read by your own user account
- Finding boxes in a screenshot does less work for each pixel

* Sat Dec 26 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.15-1
- Esc and Cancel ask before they discard edits you did not copy or save

* Sat Dec 26 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.14-1
- Packages now list every window library the app needs, so it also starts on a minimal system

* Thu Dec 24 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.13-1
- Edits can no longer be drawn or moved outside the selection

* Thu Dec 24 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.12-1
- OCR opens a box with the text, so you can fix mistakes before copying it

* Thu Dec 24 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.11-1
- Snapping finds rounded, pill-shaped and faint boxes, also when you point at their text or icon

* Thu Dec 24 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.10-1
- Blur and Pixelate hide large text too
- Labels are saved with the right size and font, on every system and in every language
- A label you are still typing is kept when you copy, save or pin
- With two monitors, only the one you are using is captured
- Whole windows can be snapped to on busy screens, and selections are exact to the pixel
- Drags no longer get stuck, and clicks no longer go through the bars
- No more black window on Windows

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.9-1
- Keep the bars off the selection, and hide them while dragging

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.8-1
- Show a notification when a full screenshot is copied or saved from a shortcut

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.7-1
- Add a button that checks for new versions
- Leave censored and blurred parts out of copied text
- Keep selections from shrinking to nothing

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.6-1
- Make blur about ten times faster and redo only the blurs that changed
- Draw shapes on screen the way they are saved

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.5-1
- Show the recording buttons, quality and frame rate on the normal bar
- Label Ctrl+R as recording the full screen when nothing is selected

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.4-1
- Add a Censor tool that covers parts of a screenshot with solid black bars (0.1.4)

* Tue Dec 22 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.3-1
- Record the screen as MP4 or GIF with selectable quality and frame rate, and run a command after saving

* Tue Dec 22 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.2-1
- Fix captures and window snapping on scaled, rotated, and multi-monitor layouts, and make portal screenshots reliable

* Mon Dec 21 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.1-1
- Use native Wayland zwlr_layer_shell_v1 overlay surface for instant zero-animation capture

* Mon Dec 21 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.0-1
- Initial release of Reticle
