use crate::write_file_atomic;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Low,
    #[default]
    Medium,
    High,
}

impl Quality {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::Low,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub save_dir: Option<PathBuf>,
    pub default_color_hex: String,
    pub default_stroke: f32,
    pub beautify_frame: bool,
    pub frame_padding: u32,
    pub frame_radius: f32,
    pub copy_exits: bool,
    pub save_exits: bool,
    pub after_save: Vec<String>,
    pub record_quality: Quality,
    pub record_fps: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            save_dir: None,
            default_color_hex: "#EF4444".to_string(),
            default_stroke: 4.0,
            beautify_frame: false,
            frame_padding: 32,
            frame_radius: 12.0,
            copy_exits: true,
            save_exits: false,
            after_save: Vec::new(),
            record_quality: Quality::Medium,
            record_fps: 60,
        }
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("reticle")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn default_screenshots_dir() -> PathBuf {
    if let Some(pics) = dirs::picture_dir() {
        pics.join("Screenshots")
    } else if let Some(home) = dirs::home_dir() {
        home.join("Pictures").join("Screenshots")
    } else {
        PathBuf::from(".")
    }
}

impl Config {
    pub fn load() -> Self {
        Self::load_from(&config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&raw).unwrap_or_else(|_| {
            let _ = fs::rename(path, path.with_extension("json.corrupt"));
            Self::default()
        })
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&config_path())
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_file_atomic(path, &json)
    }

    pub fn effective_save_dir(&self) -> PathBuf {
        self.save_dir
            .clone()
            .unwrap_or_else(default_screenshots_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn round_trip_and_partial_json_defaults() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "reticle-config-{}-{nanos}.json",
            std::process::id()
        ));
        let cfg = Config {
            save_dir: Some(PathBuf::from("/tmp/shots")),
            default_color_hex: "#3B82F6".to_string(),
            default_stroke: 6.0,
            beautify_frame: true,
            frame_padding: 40,
            frame_radius: 16.0,
            copy_exits: false,
            save_exits: true,
            after_save: vec![
                "dropline".to_string(),
                "send".to_string(),
                "{file}".to_string(),
            ],
            record_quality: Quality::High,
            record_fps: 30,
        };
        cfg.save_to(&path).expect("save config");
        let loaded = Config::load_from(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(loaded, cfg);

        fs::write(&path, "{ damaged").expect("write damaged config");
        assert_eq!(Config::load_from(&path), Config::default());
        let backup = path.with_extension("json.corrupt");
        assert_eq!(
            fs::read_to_string(&backup).expect("read backup"),
            "{ damaged"
        );
        assert!(!path.exists());
        let _ = fs::remove_file(&backup);

        let partial: Config =
            serde_json::from_str(r#"{"beautify_frame":true}"#).expect("parse partial");
        assert!(partial.beautify_frame);
        assert_eq!(partial.default_color_hex, "#EF4444");
        assert_eq!(partial.frame_padding, 32);
        assert!(partial.copy_exits);
        assert!(partial.after_save.is_empty());
        assert_eq!(partial.record_quality, Quality::Medium);
        assert_eq!(partial.record_fps, 60);
        let quality: Config =
            serde_json::from_str(r#"{"record_quality":"low"}"#).expect("parse quality");
        assert_eq!(quality.record_quality, Quality::Low);
    }
}
