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

/// Language used for OCR when the configuration does not name one.
pub const DEFAULT_OCR_LANG: &str = "eng";

/// Keep an OCR language tag to characters Tesseract accepts, so a stray shell
/// or path character in `config.json` can never reach `tesseract -l`.
pub fn sanitize_ocr_lang(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
        .collect();
    if cleaned.is_empty() {
        DEFAULT_OCR_LANG.to_string()
    } else {
        cleaned
    }
}

/// A crop remembered in `config.json` as `[x, y, width, height]`.
pub type Region = [f32; 4];

// Every field added after 0.1.0 relies on the struct-level `#[serde(default)]`,
// which fills missing keys from `Config::default()` so older files keep loading.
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
    pub ocr_lang: String,
    pub last_tool: Option<String>,
    pub last_region: Option<Region>,
    #[serde(skip)]
    pub damaged_file: Option<PathBuf>,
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
            ocr_lang: DEFAULT_OCR_LANG.to_string(),
            last_tool: None,
            last_region: None,
            damaged_file: None,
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

fn unused_backup_path(path: &Path) -> PathBuf {
    let first = path.with_extension("json.corrupt");
    std::iter::once(first)
        .chain((2..).map(|n| path.with_extension(format!("json.corrupt{n}"))))
        .find(|candidate| !candidate.exists())
        .expect("a free backup name")
}

/// Partial preference update applied onto the latest `config.json` on disk so
/// unrelated settings edited elsewhere are never overwritten by a stale copy.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ConfigPatch {
    pub default_color_hex: Option<String>,
    pub default_stroke: Option<f32>,
    pub beautify_frame: Option<bool>,
    pub record_quality: Option<Quality>,
    pub record_fps: Option<u32>,
    pub last_tool: Option<String>,
    pub last_region: Option<Region>,
}

impl ConfigPatch {
    pub fn merge(&mut self, newer: Self) {
        if newer.default_color_hex.is_some() {
            self.default_color_hex = newer.default_color_hex;
        }
        if newer.default_stroke.is_some() {
            self.default_stroke = newer.default_stroke;
        }
        if newer.beautify_frame.is_some() {
            self.beautify_frame = newer.beautify_frame;
        }
        if newer.record_quality.is_some() {
            self.record_quality = newer.record_quality;
        }
        if newer.record_fps.is_some() {
            self.record_fps = newer.record_fps;
        }
        if newer.last_tool.is_some() {
            self.last_tool = newer.last_tool;
        }
        if newer.last_region.is_some() {
            self.last_region = newer.last_region;
        }
    }

    pub fn apply(&self, cfg: &mut Config) {
        if let Some(ref hex) = self.default_color_hex {
            cfg.default_color_hex.clone_from(hex);
        }
        if let Some(stroke) = self.default_stroke {
            cfg.default_stroke = stroke;
        }
        if let Some(beautify) = self.beautify_frame {
            cfg.beautify_frame = beautify;
        }
        if let Some(quality) = self.record_quality {
            cfg.record_quality = quality;
        }
        if let Some(fps) = self.record_fps {
            cfg.record_fps = fps;
        }
        if let Some(ref tool) = self.last_tool {
            cfg.last_tool = Some(tool.clone());
        }
        if let Some(region) = self.last_region {
            cfg.last_region = Some(region);
        }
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
            let path = &crate::follow_link(path);
            let backup = unused_backup_path(path);
            let moved = fs::rename(path, &backup).is_ok();
            Self {
                damaged_file: Some(if moved { backup } else { path.to_path_buf() }),
                ..Self::default()
            }
        })
    }

    pub fn damage_message(&self) -> Option<String> {
        let name = self.damaged_file.as_ref()?.file_name()?.to_string_lossy();
        Some(format!(
            "Settings were damaged, using defaults. Kept as {name}"
        ))
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&config_path())
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_file_atomic(&crate::follow_link(path), &json)
    }

    /// Re-read `path`, apply only the fields present in `patch`, and write it back atomically.
    pub fn apply_patch_to(path: &Path, patch: &ConfigPatch) -> io::Result<()> {
        let mut current = match fs::read(path) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(io::Error::other)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(err) => return Err(err),
        };
        patch.apply(&mut current);
        current.save_to(path)
    }

    pub fn effective_save_dir(&self) -> PathBuf {
        self.save_dir
            .clone()
            .unwrap_or_else(default_screenshots_dir)
    }

    /// `TESSERACT_LANG` or else the configured OCR language, safe to hand to `tesseract -l`.
    pub fn sanitized_ocr_lang(&self) -> String {
        sanitize_ocr_lang(
            crate::ocr::env_ocr_lang()
                .as_ref()
                .unwrap_or(&self.ocr_lang),
        )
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
            ocr_lang: "deu+eng".to_string(),
            last_tool: Some("censor".to_string()),
            last_region: Some([10.0, 20.0, 300.0, 200.0]),
            damaged_file: None,
        };
        cfg.save_to(&path).expect("save config");
        let loaded = Config::load_from(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(loaded, cfg);

        for (content, extension) in [("{ damaged", "json.corrupt"), ("[ again", "json.corrupt2")] {
            fs::write(&path, content).expect("write damaged config");
            let backup = path.with_extension(extension);
            let loaded = Config::load_from(&path);
            assert_eq!(loaded.damaged_file.as_ref(), Some(&backup));
            assert!(
                loaded
                    .damage_message()
                    .is_some_and(|m| m.ends_with(extension))
            );
            assert_eq!(loaded.after_save, Config::default().after_save);
            assert!(!path.exists());
        }
        for (content, extension) in [("{ damaged", "json.corrupt"), ("[ again", "json.corrupt2")] {
            let backup = path.with_extension(extension);
            assert_eq!(fs::read_to_string(&backup).expect("read backup"), content);
            let _ = fs::remove_file(&backup);
        }
        assert_eq!(Config::default().damage_message(), None);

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

    #[cfg(unix)]
    #[test]
    fn a_symlinked_settings_file_stays_a_link() {
        let dir = std::env::temp_dir().join(format!("reticle-config-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("dotfiles")).expect("create dotfiles");
        let (link, real) = (dir.join("config.json"), dir.join("dotfiles/reticle.json"));
        std::os::unix::fs::symlink("dotfiles/reticle.json", &link).expect("create link");

        // The first round creates the missing target, the second one replaces it.
        for stroke in [6.0, 8.0] {
            let cfg = Config {
                default_stroke: stroke,
                ..Config::default()
            };
            cfg.save_to(&link).expect("save through the link");
            assert!(link.is_symlink());
            assert_eq!(Config::load_from(&real), cfg);
        }

        fs::write(&real, "{ damaged").expect("write damaged config");
        let damaged = Config::load_from(&link);
        let backup = damaged.damaged_file.expect("a backup of the damaged file");
        assert_eq!(
            fs::read_to_string(backup).expect("read backup"),
            "{ damaged"
        );
        assert!(link.is_symlink());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn patching_settings_preserves_changes_made_elsewhere() {
        let dir = std::env::temp_dir().join(format!("reticle-config-patch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.json");

        let external = Config {
            after_save: vec!["dropline".to_string(), "{file}".to_string()],
            record_quality: Quality::High,
            save_dir: Some(PathBuf::from("/tmp/custom")),
            ..Config::default()
        };
        external.save_to(&path).expect("write external config");

        let mut patch = ConfigPatch {
            default_color_hex: Some("#22C55E".to_string()),
            ..ConfigPatch::default()
        };
        patch.merge(ConfigPatch {
            last_tool: Some("censor".to_string()),
            ..ConfigPatch::default()
        });
        Config::apply_patch_to(&path, &patch).expect("apply patch");

        let reloaded = Config::load_from(&path);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(reloaded.default_color_hex, "#22C55E");
        assert_eq!(reloaded.last_tool.as_deref(), Some("censor"));
        assert_eq!(reloaded.after_save, external.after_save);
        assert_eq!(reloaded.record_quality, Quality::High);
        assert_eq!(reloaded.save_dir, external.save_dir);
    }

    #[test]
    fn old_settings_get_the_new_defaults() {
        // A 0.1.16 file knows nothing about OCR language, the last tool or the last crop.
        let old = r##"{
            "default_color_hex": "#3B82F6",
            "default_stroke": 6.0,
            "after_save": ["dropline", "send", "{file}"]
        }"##;
        let cfg: Config = serde_json::from_str(old).expect("parse old settings");
        assert_eq!(cfg.default_color_hex, "#3B82F6");
        assert_eq!(cfg.after_save.len(), 3);
        assert_eq!(cfg.ocr_lang, "eng");
        assert_eq!(cfg.sanitized_ocr_lang(), "eng");
        assert_eq!(cfg.last_tool, None);
        assert_eq!(cfg.last_region, None);

        let saved: Config = serde_json::from_str(
            r#"{"ocr_lang":"deu","last_tool":"arrow","last_region":[10,20,300,200]}"#,
        )
        .expect("parse new settings");
        assert_eq!(saved.sanitized_ocr_lang(), "deu");
        assert_eq!(saved.last_tool.as_deref(), Some("arrow"));
        assert_eq!(saved.last_region, Some([10.0, 20.0, 300.0, 200.0]));
    }

    #[test]
    fn sanitized_ocr_lang_accepts_valid_codes_and_falls_back_to_eng() {
        let cfg = |lang: &str| Config {
            ocr_lang: lang.to_string(),
            ..Config::default()
        };

        for valid in ["eng", "eng+deu", "chi_sim"] {
            assert_eq!(cfg(valid).sanitized_ocr_lang(), valid, "keeping {valid:?}");
        }

        // Nothing Tesseract could use survives here, so the default takes over.
        for unusable in ["", "   ", "\t\n", ";", "../", "$()", "  .  "] {
            let sanitized = cfg(unusable).sanitized_ocr_lang();
            assert_eq!(sanitized, "eng", "falling back for {unusable:?}");
        }

        // Shell and path characters are dropped instead of reaching `tesseract -l`.
        for (raw, expected) in [("; rm -rf", "rm-rf"), ("../etc", "etc")] {
            let sanitized = cfg(raw).sanitized_ocr_lang();
            assert_eq!(sanitized, expected, "sanitizing {raw:?}");
            assert!(
                sanitized
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')),
                "{raw:?} kept a disallowed character"
            );
        }
    }

    #[test]
    fn last_tool_and_last_region_survive_a_json_round_trip() {
        let cfg = Config {
            last_tool: Some("censor".to_string()),
            last_region: Some([12.5, 34.0, 640.0, 480.0]),
            ..Config::default()
        };
        let json = serde_json::to_string(&cfg).expect("serialize config");
        let loaded: Config = serde_json::from_str(&json).expect("parse config");
        assert_eq!(loaded.last_tool.as_deref(), Some("censor"));
        assert_eq!(loaded.last_region, Some([12.5, 34.0, 640.0, 480.0]));
        assert_eq!(loaded, cfg);

        // A file from before 0.1.17 has neither key, so nothing is remembered.
        let old_json = r#"{"default_stroke":6.0}"#;
        let older: Config = serde_json::from_str(old_json).expect("parse older config");
        assert_eq!(older.last_tool, None);
        assert_eq!(older.last_region, None);

        // A default config writes no remembered tool or crop and reloads the same way.
        let default_json = serde_json::to_string(&Config::default()).expect("serialize default");
        let cleared: Config = serde_json::from_str(&default_json).expect("parse default");
        assert_eq!(cleared.last_tool, None);
        assert_eq!(cleared.last_region, None);
    }

    #[test]
    fn ocr_lang_cannot_carry_shell_or_path_characters() {
        let cfg = |lang: &str| Config {
            ocr_lang: lang.to_string(),
            ..Config::default()
        };
        for (raw, expected) in [
            ("eng", "eng"),
            ("deu+eng", "deu+eng"),
            ("chi_sim", "chi_sim"),
            ("  osd  ", "osd"),
            ("../eng", "eng"),
            ("eng; rm -rf /", "engrm-rf"),
            ("$(id)", "id"),
            ("", "eng"),
            ("   ", "eng"),
            (".", "eng"),
            ("/", "eng"),
        ] {
            let sanitized = cfg(raw).sanitized_ocr_lang();
            assert_eq!(sanitized, expected, "sanitizing {raw:?}");
            assert!(
                sanitized
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')),
                "{raw:?} kept a disallowed character"
            );
        }
    }
}
