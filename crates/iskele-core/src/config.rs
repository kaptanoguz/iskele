//! Configuration schema and persistence helpers for İskele.

use crate::error::{IskeleError, Result};
use crate::widget::WidgetId;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Screen edge where the primary dock is anchored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockPosition {
    #[default]
    Bottom,
    Left,
    Right,
}

/// Visibility behavior for the dock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HideMode {
    AlwaysVisible,
    AutoHide,
    #[default]
    IntelliHide,
}

/// Multi-monitor placement mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiMonitorMode {
    PrimaryOnly,
    #[default]
    AllMonitors,
    ActiveMonitor,
}

/// Surface rendering strategy for the floating dock container.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassMode {
    /// Liquid/frosted glass: cropped blurred Cinnamon wallpaper + specular sheen + glass rim.
    #[default]
    #[serde(alias = "wallpaper_blur")]
    Glass,
    /// Balanced translucent semi-matte satin surface without wallpaper bleed-through.
    #[serde(alias = "translucent")]
    SemiMatte,
    /// Solid opaque matte surface with crisp contrast for modular widget cards.
    Matte,
}

/// Display layout for folder stack popovers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderStackViewMode {
    #[default]
    Fan,
    Grid,
    List,
}

/// Geometry and spacing parameters for the dock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockGeometryConfig {
    /// Base icon size in logical pixels.
    pub icon_size: f64,
    /// Horizontal/vertical spacing between icons in logical pixels.
    pub icon_spacing: f64,
    /// Padding along the main axis of the dock pill.
    pub padding_main: f64,
    /// Padding along the cross axis of the dock pill.
    pub padding_cross: f64,
    /// Distance between the screen edge and the floating dock pill.
    pub margin_edge: i32,
    /// Corner radius of the floating dock pill in logical pixels.
    pub corner_radius: f64,
    /// Whether to reserve X11 `_NET_WM_STRUT_PARTIAL` work-area when visible.
    pub reserve_strut: bool,
}

impl Default for DockGeometryConfig {
    fn default() -> Self {
        Self {
            icon_size: 48.0,
            icon_spacing: 10.0,
            padding_main: 14.0,
            padding_cross: 10.0,
            margin_edge: 10,
            corner_radius: 20.0,
            reserve_strut: true,
        }
    }
}

/// Magnification curve and spring physics parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MagnificationConfig {
    /// Enable macOS-style fisheye magnification on pointer hover.
    pub enabled: bool,
    /// Maximum scale factor at pointer center (e.g., `1.6`).
    pub max_scale: f64,
    /// Influence radius around the pointer in logical pixels.
    pub radius_px: f64,
    /// Spring stiffness constant for smooth icon interpolation.
    pub spring_stiffness: f64,
    /// Spring damping ratio (`1.0` = critically damped).
    pub spring_damping: f64,
}

impl Default for MagnificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_scale: 1.55,
            radius_px: 140.0,
            spring_stiffness: 480.0,
            spring_damping: 1.0,
        }
    }
}

/// Icon interaction animation toggles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct AnimationConfig {
    pub hover_lift: bool,
    /// Show the joined hover panel above a dock icon.
    pub hover_panel: bool,
    pub launch_bounce: bool,
    pub restore_bounce: bool,
    pub attention_bounce: bool,
    pub duration_ms: u32,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            hover_lift: true,
            hover_panel: true,
            launch_bounce: true,
            restore_bounce: true,
            attention_bounce: true,
            duration_ms: 220,
        }
    }
}

/// Visual theme, glass surface, and icon pack settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Built-in or custom theme identifier (e.g., `"midnight-glass"`).
    pub theme_id: String,
    /// Glass rendering mode compatible with Cinnamon/Muffin.
    pub glass_mode: GlassMode,
    /// Dock background opacity (`0.0..=1.0`).
    pub opacity: f64,
    /// Blur radius in pixels when `glass_mode == GlassMode::Glass`.
    pub blur_radius: u32,
    /// Optional custom Freedesktop icon theme override.
    pub icon_pack: Option<String>,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme_id: "midnight-glass".to_owned(),
            glass_mode: GlassMode::Glass,
            opacity: 0.78,
            blur_radius: 24,
            icon_pack: None,
        }
    }
}

/// Optional top status strip / Dynamic Island bar configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopStripConfig {
    pub enabled: bool,
    pub dynamic_island: bool,
    pub height_px: u32,
    pub left_widgets: Vec<WidgetId>,
    pub center_widgets: Vec<WidgetId>,
    pub right_widgets: Vec<WidgetId>,
}

impl Default for TopStripConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            dynamic_island: true,
            height_px: 30,
            left_widgets: vec![WidgetId::SystemStats, WidgetId::NetSpeed],
            center_widgets: vec![WidgetId::Media, WidgetId::Clock],
            right_widgets: vec![
                WidgetId::Tray,
                WidgetId::QuickSettings,
                WidgetId::Battery,
                WidgetId::Audio,
            ],
        }
    }
}

/// Cinnamon-specific desktop integration options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CinnamonIntegrationConfig {
    /// Temporarily hide Cinnamon's native bottom panel while İskele runs.
    pub auto_hide_cinnamon_panel: bool,
    /// Always restore Cinnamon's panel cleanly on exit or crash watchdog recovery.
    pub restore_panel_on_exit: bool,
}

impl Default for CinnamonIntegrationConfig {
    fn default() -> Self {
        Self {
            auto_hide_cinnamon_panel: false,
            restore_panel_on_exit: true,
        }
    }
}

/// Pinned dock item variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PinnedItem {
    /// Pinned `.desktop` application entry (e.g., `"firefox.desktop"`).
    App { desktop_id: String },
    /// Expandable folder stack (e.g., Downloads).
    FolderStack {
        path: PathBuf,
        label: String,
        #[serde(default)]
        view_mode: FolderStackViewMode,
    },
    /// User-defined folder/group of related applications.
    AppGroup {
        id: String,
        label: String,
        desktop_ids: Vec<String>,
    },
    /// Visual divider between dock sections.
    Separator,
    /// Freedesktop Trash item.
    Trash,
    /// Show Desktop shell toggle (`_NET_SHOWING_DESKTOP`).
    ShowDesktop,
    /// Cinnamon application menu / launcher trigger.
    Launcher,
    /// Cinnamon Expo / window overview trigger.
    Expo,
}

/// Placement and options for a dock widget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetPlacement {
    pub id: WidgetId,
    pub enabled: bool,
    pub compact: bool,
    pub settings: serde_json::Value,
}

impl Default for WidgetPlacement {
    fn default() -> Self {
        Self {
            id: WidgetId::Clock,
            enabled: true,
            compact: false,
            settings: serde_json::Value::Object(serde_json::Map::new()),
        }
    }
}

/// Root configuration structure persisted as TOML (`~/.config/iskele/config.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IskeleConfig {
    pub position: DockPosition,
    pub hide_mode: HideMode,
    pub hide_for_fullscreen: bool,
    pub multi_monitor: MultiMonitorMode,
    pub geometry: DockGeometryConfig,
    pub magnification: MagnificationConfig,
    pub animations: AnimationConfig,
    pub appearance: AppearanceConfig,
    pub top_strip: TopStripConfig,
    pub cinnamon: CinnamonIntegrationConfig,
    pub pinned_items: Vec<PinnedItem>,
    pub dock_widgets: Vec<WidgetPlacement>,
    /// Preferred city name for the Weather widget (geocoded via Open-Meteo).
    #[serde(default = "default_weather_city")]
    pub weather_city: String,
    /// Whether the user has completed or skipped the first-launch setup wizard.
    pub onboarding_completed: bool,
}

fn default_weather_city() -> String {
    "Istanbul".to_owned()
}

impl Default for IskeleConfig {
    fn default() -> Self {
        Self {
            position: DockPosition::Bottom,
            hide_mode: HideMode::IntelliHide,
            hide_for_fullscreen: true,
            multi_monitor: MultiMonitorMode::AllMonitors,
            geometry: DockGeometryConfig::default(),
            magnification: MagnificationConfig::default(),
            animations: AnimationConfig::default(),
            appearance: AppearanceConfig::default(),
            top_strip: TopStripConfig::default(),
            cinnamon: CinnamonIntegrationConfig::default(),
            pinned_items: vec![
                PinnedItem::Launcher,
                PinnedItem::Separator,
                PinnedItem::ShowDesktop,
                PinnedItem::Trash,
            ],
            dock_widgets: vec![
                WidgetPlacement {
                    id: WidgetId::Media,
                    enabled: true,
                    compact: false,
                    settings: serde_json::Value::Object(serde_json::Map::new()),
                },
                WidgetPlacement {
                    id: WidgetId::SystemStats,
                    enabled: true,
                    compact: true,
                    settings: serde_json::Value::Object(serde_json::Map::new()),
                },
                WidgetPlacement {
                    id: WidgetId::QuickSettings,
                    enabled: true,
                    compact: false,
                    settings: serde_json::Value::Object(serde_json::Map::new()),
                },
                WidgetPlacement {
                    id: WidgetId::Clock,
                    enabled: true,
                    compact: false,
                    settings: serde_json::Value::Object(serde_json::Map::new()),
                },
            ],
            weather_city: default_weather_city(),
            onboarding_completed: false,
        }
    }
}

/// Returns the default configuration file path (`$XDG_CONFIG_HOME/iskele/config.toml`).
pub fn default_config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("iskele")
        .join("config.toml")
}

/// Loads configuration from `path`, returning [`IskeleConfig::default`] if the file does not exist.
pub fn load_config(path: &Path) -> Result<IskeleConfig> {
    if !path.exists() {
        return Ok(IskeleConfig::default());
    }
    let raw = fs::read_to_string(path).map_err(|source| IskeleError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    Ok(toml::from_str(&raw)?)
}

/// Saves configuration to `path`, creating parent directories when needed.
pub fn save_config(path: &Path, config: &IskeleConfig) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| IskeleError::Io {
            path: Some(parent.to_path_buf()),
            source,
        })?;
    }
    let body = toml::to_string_pretty(config)?;
    fs::write(path, body).map_err(|source| IskeleError::Io {
        path: Some(path.to_path_buf()),
        source,
    })
}
