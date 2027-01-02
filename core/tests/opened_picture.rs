#![cfg(target_os = "linux")]

use reticle_core::detect::SnapMap;
use reticle_core::{ColorRgba, Rect, RgbaFrame};
use std::os::unix::fs::PermissionsExt;

const SWAYMSG: &str = r#"#!/bin/sh
echo '{"type":"con","name":"Live","visible":true,"rect":{"x":100,"y":50,"width":300,"height":100}}'
"#;

// Alone in its file, because it replaces the environment that all tests of a process share.
#[test]
fn open_windows_are_ignored_for_an_opened_picture() {
    let dir = std::env::temp_dir().join(format!("reticle-swaymsg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create stub folder");
    let stub = dir.join("swaymsg");
    std::fs::write(&stub, SWAYMSG).expect("write stub");
    std::fs::set_permissions(&stub, PermissionsExt::from_mode(0o755)).expect("make executable");
    unsafe {
        std::env::remove_var("UMBRIEL_SOCKET");
        std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE");
        std::env::set_var("SWAYSOCK", "stub");
        std::env::set_var("PATH", &dir);
    }

    let blank = RgbaFrame::new_filled(700, 200, ColorRgba::rgb(255, 255, 255));
    let screen = Some(Rect::new(0.0, 0.0, 700.0, 200.0));
    let captured = SnapMap::detect(&blank, screen, true);
    let opened = SnapMap::detect(&blank, screen, false);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(captured.v_edges, vec![0.0, 100.0, 400.0, 700.0]);
    assert!(opened.boxes.is_empty());
    assert_eq!(opened.v_edges, vec![0.0, 700.0]);
}
