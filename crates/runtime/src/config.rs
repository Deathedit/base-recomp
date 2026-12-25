//! The runtime's view of `config/game.toml`: the `[title]` and `[video]`
//! sections (the recompiler's fields are ignored here).
//!
//! The file is `--config FILE`, else `RECOMP_CONFIG`, else
//! `config/game.toml` in the current directory; a missing file means the
//! defaults. The title name falls back to the XEX's XDBF title, then to its
//! original PE name.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Deserialize, Default, Clone, Debug)]
pub struct GameConfig {
    #[serde(default)]
    pub title: Title,
    #[serde(default)]
    pub video: Video,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Title {
    /// Shown in the window title and the overlay; empty = from the XEX.
    #[serde(default)]
    pub name: String,
    /// The title id as hex (informational; XAM reports the XEX's own).
    #[serde(default)]
    pub title_id: String,
    /// The XEX inside the game directory that the runtime loads.
    #[serde(default = "default_xex")]
    pub xex: String,
    /// The runtime binary's name, and its log's: recomp-init gives the Cargo
    /// binary this name (`xrun` in the unnamed skeleton); the runtime warns
    /// when it runs under another.
    #[serde(default = "default_runtime")]
    pub runtime_binary: String,
    /// The game's target frame rate (the overlay's stats); unset = 30.
    #[serde(default)]
    pub target_fps: Option<f32>,
}

impl Default for Title {
    fn default() -> Self {
        Title {
            name: String::new(),
            title_id: String::new(),
            xex: default_xex(),
            runtime_binary: default_runtime(),
            target_fps: None,
        }
    }
}

fn default_xex() -> String {
    "default.xex".into()
}
fn default_runtime() -> String {
    "xrun".into()
}

#[derive(Deserialize, Clone, Copy, Debug)]
pub struct Video {
    /// The display mode reported to the game (VdQueryVideoMode,
    /// XGetVideoMode, the display info) and the window's default size.
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
}

impl Default for Video {
    fn default() -> Self {
        Video { width: default_width(), height: default_height() }
    }
}

fn default_width() -> u32 {
    1280
}
fn default_height() -> u32 {
    720
}

static CONFIG: OnceLock<GameConfig> = OnceLock::new();
static XEX_TITLE: OnceLock<String> = OnceLock::new();

/// The config file to read: `explicit`, else `RECOMP_CONFIG`, else
/// `config/game.toml`.
pub fn path(explicit: Option<&Path>) -> PathBuf {
    explicit
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("RECOMP_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("config/game.toml"))
}

/// Reads the config (once; later calls keep the first). Errors are logged
/// and leave the defaults.
pub fn init(explicit: Option<&Path>) -> &'static GameConfig {
    CONFIG.get_or_init(|| {
        let p = path(explicit);
        match std::fs::read_to_string(&p) {
            Ok(text) => match toml::from_str::<GameConfig>(&text) {
                Ok(c) => {
                    tracing::info!("[config] {}", p.display());
                    c
                }
                Err(e) => {
                    tracing::warn!("[config] {}: {e}; using the defaults", p.display());
                    GameConfig::default()
                }
            },
            Err(_) => {
                tracing::info!("[config] no {}; using the defaults", p.display());
                GameConfig::default()
            }
        }
    })
}

/// The config (the defaults if `init` hasn't run, e.g. in tests).
pub fn get() -> &'static GameConfig {
    CONFIG.get_or_init(GameConfig::default)
}

/// The display mode reported to the game: `RECOMP_VIDEO_MODE=WxH`, else
/// `[video]` (default 1280x720).
pub fn video_mode() -> (u32, u32) {
    static MODE: OnceLock<(u32, u32)> = OnceLock::new();
    *MODE.get_or_init(|| {
        std::env::var("RECOMP_VIDEO_MODE")
            .ok()
            .and_then(|v| parse_size(&v))
            .unwrap_or((get().video.width, get().video.height))
    })
}

/// "WxH" -> (W, H).
pub fn parse_size(v: &str) -> Option<(u32, u32)> {
    let (w, h) = v.split_once(['x', 'X'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Records the XEX's own title (XDBF title name, else the original PE
/// name), the fallback for `[title] name`.
pub fn set_xex_title(x: &xex::Xex) {
    let name = x
        .xdbf()
        .and_then(|b| xex::xdbf::Xdbf::parse(b).ok())
        .and_then(|db| db.title_name())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| x.original_name.clone());
    if let Some(n) = name {
        let _ = XEX_TITLE.set(n);
    }
}

/// The game's display name.
pub fn title_name() -> String {
    let n = get().title.name.trim();
    if !n.is_empty() {
        return n.to_string();
    }
    XEX_TITLE.get().cloned().unwrap_or_else(|| "Xbox 360 title".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_template_sections() {
        let c: GameConfig = toml::from_str(
            "xex = \"game/default.xex\"\nshard_insns = 1\n[title]\nname = \"Game\"\ntitle_id = \"12345678\"\ntarget_fps = 60.0\n[video]\nwidth = 1920\nheight = 1080\n[helpers]\nsavegprlr_14 = 0\n",
        )
        .unwrap();
        assert_eq!(c.title.name, "Game");
        assert_eq!(c.title.xex, "default.xex");
        assert_eq!(c.title.runtime_binary, "xrun");
        assert_eq!(c.title.target_fps, Some(60.0));
        assert_eq!((c.video.width, c.video.height), (1920, 1080));
        let d: GameConfig = toml::from_str("").unwrap();
        assert_eq!((d.video.width, d.video.height), (1280, 720));
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_size("640X480"), Some((640, 480)));
        assert_eq!(parse_size("0x1"), None);
        assert_eq!(parse_size("big"), None);
    }
}
