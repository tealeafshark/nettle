// SPDX-License-Identifier: GPL-3.0-only

//! Persistent user settings for Nettle stored in `~/.local/share/nettle/settings.json`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaptureTarget {
    #[default]
    FullScreen,
    SingleApp,
    CroppedArea,
}

impl CaptureTarget {
    pub const ALL: [Self; 3] = [Self::FullScreen, Self::SingleApp, Self::CroppedArea];

    pub fn label(self) -> &'static str {
        match self {
            Self::FullScreen => "Full Screen",
            Self::SingleApp => "Single App",
            Self::CroppedArea => "Cropped Area",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::FullScreen => "video-display-symbolic",
            Self::SingleApp => "application-x-executable-symbolic",
            Self::CroppedArea => "edit-select-all-symbolic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExportFormat {
    #[default]
    Mp4,
    Webm,
    Mkv,
    Gif,
}

impl ExportFormat {
    pub const ALL: [Self; 4] = [Self::Mp4, Self::Webm, Self::Mkv, Self::Gif];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4 (H.264)",
            Self::Webm => "WebM (VP9)",
            Self::Mkv => "MKV (H.264)",
            Self::Gif => "Animated GIF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
            Self::Mkv => "mkv",
            Self::Gif => "gif",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExportQuality {
    Compact,
    #[default]
    High,
    Studio,
}

impl ExportQuality {
    pub const ALL: [Self; 3] = [Self::Compact, Self::High, Self::Studio];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::High => "High",
            Self::Studio => "Studio",
        }
    }

    pub fn x264_crf(self) -> u8 {
        match self {
            Self::Compact => 26,
            Self::High => 20,
            Self::Studio => 15,
        }
    }

    pub fn vp9_crf(self) -> u8 {
        match self {
            Self::Compact => 34,
            Self::High => 28,
            Self::Studio => 22,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_fps() -> u32 {
    60
}

fn default_countdown() -> u32 {
    3
}

fn default_stage_opacity() -> f32 {
    0.42
}

fn default_panel_opacity() -> f32 {
    0.84
}

fn default_save_dir() -> PathBuf {
    dirs::video_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")))
        .join("Nettle")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NettleSettings {
    pub save_dir: PathBuf,
    #[serde(default = "default_fps")]
    pub capture_fps: u32,
    #[serde(default = "default_countdown")]
    pub countdown_secs: u32,
    #[serde(default = "default_true")]
    pub show_cursor: bool,
    #[serde(default = "default_true")]
    pub record_system_audio: bool,
    pub record_mic_audio: bool,
    #[serde(default = "default_true")]
    pub separate_mic_track: bool,
    #[serde(default = "default_true")]
    pub auto_open_editor: bool,
    pub default_export_format: ExportFormat,
    pub default_export_quality: ExportQuality,
    #[serde(default = "default_stage_opacity")]
    pub stage_opacity: f32,
    #[serde(default = "default_panel_opacity")]
    pub panel_opacity: f32,
}

impl Default for NettleSettings {
    fn default() -> Self {
        Self {
            save_dir: default_save_dir(),
            capture_fps: default_fps(),
            countdown_secs: default_countdown(),
            show_cursor: true,
            record_system_audio: true,
            record_mic_audio: false,
            separate_mic_track: true,
            auto_open_editor: true,
            default_export_format: ExportFormat::Mp4,
            default_export_quality: ExportQuality::High,
            stage_opacity: default_stage_opacity(),
            panel_opacity: default_panel_opacity(),
        }
    }
}

impl NettleSettings {
    pub fn settings_path() -> Option<PathBuf> {
        dirs::data_local_dir().map(|d| d.join("nettle").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::settings_path() else {
            return Self::default();
        };
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let mut s: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        s.stage_opacity = s.stage_opacity.clamp(0.15, 1.0);
        s.panel_opacity = s.panel_opacity.clamp(0.50, 1.0);
        s.capture_fps = if s.capture_fps <= 30 { 30 } else { 60 };
        s
    }

    pub fn save(&self) {
        let Some(path) = Self::settings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}
