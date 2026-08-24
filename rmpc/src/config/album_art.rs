use std::{sync::Arc, time::Duration};

use rmpc_mpd::mpd_client::AlbumArtOrder;
use rmpc_shared::paths::utils::tilde_expand;
use serde::{Deserialize, Serialize};
use strum::Display;

use super::Size;
use crate::shared::terminal::ImageBackend;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(default)]
pub struct AlbumArtConfigFile {
    pub method: ImageMethodFile,
    pub order: AlbumArtOrderFile,
    pub max_size_px: Size,
    pub disabled_protocols: Vec<String>,
    pub vertical_align: VerticalAlignFile,
    pub horizontal_align: HorizontalAlignFile,
    pub custom_loader: Option<Vec<String>>,
    pub slideshow: SlideshowConfigFile,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(default)]
pub struct SlideshowConfigFile {
    pub enabled: bool,
    pub interval_ms: u64,
    pub include_directory: bool,
}

impl Default for SlideshowConfigFile {
    fn default() -> Self {
        Self { enabled: false, interval_ms: 10_000, include_directory: true }
    }
}

#[derive(Debug, Default, Clone)]
pub struct SlideshowConfig {
    pub enabled: bool,
    pub interval: Duration,
    pub include_directory: bool,
}

impl From<SlideshowConfigFile> for SlideshowConfig {
    fn from(value: SlideshowConfigFile) -> Self {
        Self {
            enabled: value.enabled,
            interval: Duration::from_millis(value.interval_ms),
            include_directory: value.include_directory,
        }
    }
}

impl Default for AlbumArtConfigFile {
    fn default() -> Self {
        Self {
            method: ImageMethodFile::default(),
            order: AlbumArtOrderFile::default(),
            max_size_px: Size::default(),
            disabled_protocols: vec!["http://".to_string(), "https://".to_string()],
            vertical_align: VerticalAlignFile::default(),
            horizontal_align: HorizontalAlignFile::default(),
            custom_loader: None,
            slideshow: SlideshowConfigFile::default(),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct AlbumArtConfig {
    pub method: ImageMethod,
    pub order: AlbumArtOrder,
    pub max_size_px: Size,
    pub disabled_protocols: Vec<String>,
    pub vertical_align: VerticalAlign,
    pub horizontal_align: HorizontalAlign,
    pub custom_loader: Option<Arc<Vec<String>>>,
    pub slideshow: SlideshowConfig,
}

#[derive(Default, Display, Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum HorizontalAlignFile {
    Left,
    #[default]
    Center,
    Right,
}
#[derive(Default, Display, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HorizontalAlign {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Default, Display, Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum AlbumArtOrderFile {
    #[default]
    EmbeddedFirst,
    FileFirst,
    EmbeddedOnly,
    FileOnly,
}

#[derive(Default, Display, Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum VerticalAlignFile {
    Top,
    #[default]
    Center,
    Bottom,
}
#[derive(Default, Display, Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerticalAlign {
    Top,
    #[default]
    Center,
    Bottom,
}

#[derive(Default, Display, Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum ImageMethodFile {
    Kitty,
    UeberzugWayland,
    UeberzugX11,
    Iterm2,
    Sixel,
    Block,
    None,
    #[default]
    Auto,
}

#[derive(Default, Display, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageMethod {
    Kitty,
    UeberzugWayland,
    UeberzugX11,
    Iterm2,
    Sixel,
    None,
    #[default]
    Block,
}

impl From<AlbumArtConfigFile> for AlbumArtConfig {
    fn from(value: AlbumArtConfigFile) -> Self {
        let size = value.max_size_px;
        AlbumArtConfig {
            method: ImageMethod::default(),
            order: match value.order {
                AlbumArtOrderFile::EmbeddedFirst => AlbumArtOrder::EmbeddedFirst,
                AlbumArtOrderFile::FileFirst => AlbumArtOrder::FileFirst,
                AlbumArtOrderFile::EmbeddedOnly => AlbumArtOrder::EmbeddedOnly,
                AlbumArtOrderFile::FileOnly => AlbumArtOrder::FileOnly,
            },
            max_size_px: Size {
                width: if size.width == 0 { u16::MAX } else { size.width },
                height: if size.height == 0 { u16::MAX } else { size.height },
            },
            disabled_protocols: value.disabled_protocols,
            vertical_align: value.vertical_align.into(),
            horizontal_align: value.horizontal_align.into(),
            custom_loader: value.custom_loader.map(|arr| {
                Arc::new(arr.into_iter().map(|v| tilde_expand(&v).into_owned()).collect())
            }),
            slideshow: value.slideshow.into(),
        }
    }
}

impl From<VerticalAlignFile> for VerticalAlign {
    fn from(value: VerticalAlignFile) -> Self {
        match value {
            VerticalAlignFile::Top => VerticalAlign::Top,
            VerticalAlignFile::Center => VerticalAlign::Center,
            VerticalAlignFile::Bottom => VerticalAlign::Bottom,
        }
    }
}

impl From<HorizontalAlignFile> for HorizontalAlign {
    fn from(value: HorizontalAlignFile) -> Self {
        match value {
            HorizontalAlignFile::Left => HorizontalAlign::Left,
            HorizontalAlignFile::Center => HorizontalAlign::Center,
            HorizontalAlignFile::Right => HorizontalAlign::Right,
        }
    }
}

impl From<ImageBackend> for ImageMethod {
    fn from(value: ImageBackend) -> Self {
        match value {
            ImageBackend::Kitty => ImageMethod::Kitty,
            ImageBackend::Iterm2 => ImageMethod::Iterm2,
            ImageBackend::Sixel => ImageMethod::Sixel,
            ImageBackend::UeberzugWayland => ImageMethod::UeberzugWayland,
            ImageBackend::UeberzugX11 => ImageMethod::UeberzugX11,
            ImageBackend::Block => ImageMethod::Block,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn slideshow_is_disabled_by_default() {
        let file = AlbumArtConfigFile::default();

        assert!(!file.slideshow.enabled);
        assert_eq!(file.slideshow.interval_ms, 10_000);
        assert!(file.slideshow.include_directory);
    }

    #[test]
    fn slideshow_file_config_converts_to_runtime_config() {
        let file = AlbumArtConfigFile {
            slideshow: SlideshowConfigFile {
                enabled: true,
                interval_ms: 5000,
                include_directory: false,
            },
            ..Default::default()
        };

        let config: AlbumArtConfig = file.into();

        assert!(config.slideshow.enabled);
        assert_eq!(config.slideshow.interval, Duration::from_millis(5000));
        assert!(!config.slideshow.include_directory);
    }
}
