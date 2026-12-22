//! Pure settings model: field catalog, config edits, and persistence.
//!
//! GTK is intentionally absent so these rules run in CI without a display.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use iskele_core::{
    DockPosition, FolderStackViewMode, GlassMode, HideMode, IskeleConfig, MultiMonitorMode,
    PinnedItem, ThemeProvider, WidgetId, WidgetPlacement,
};
use iskele_theme::DefaultThemeProvider;

/// Screen-width breakpoint for the settings shell, in logical pixels.
///
/// Widths below this use a top stack switcher. Wider windows use a sidebar.
pub(crate) const NARROW_BREAKPOINT_PX: i32 = 760;

/// `true` when the sidebar should be visible.
///
/// A non-positive width means the window has not been mapped yet, so the wide
/// layout stays in place until GTK reports a real size.
#[must_use]
pub(crate) const fn use_sidebar(width: i32) -> bool {
    width <= 0 || width >= NARROW_BREAKPOINT_PX
}

/// Non-AI dock and top-strip widgets, in catalog order.
///
/// `widget_label` matches every [`WidgetId`]. Do not add AI or LLM quota widgets.
pub(crate) const NON_AI_WIDGETS: &[WidgetId] = &[
    WidgetId::Clock,
    WidgetId::Weather,
    WidgetId::DayProgress,
    WidgetId::Stopwatch,
    WidgetId::Countdown,
    WidgetId::Focus,
    WidgetId::SystemStats,
    WidgetId::NetSpeed,
    WidgetId::Battery,
    WidgetId::BluetoothBattery,
    WidgetId::Storage,
    WidgetId::Media,
    WidgetId::Audio,
    WidgetId::QuickSettings,
    WidgetId::KeyboardLayout,
    WidgetId::Screenshot,
    WidgetId::Tray,
];

#[must_use]
pub(crate) const fn widget_label(id: WidgetId) -> &'static str {
    match id {
        WidgetId::Clock => "Clock",
        WidgetId::Weather => "Weather",
        WidgetId::DayProgress => "Day progress",
        WidgetId::Stopwatch => "Stopwatch",
        WidgetId::Countdown => "Countdown",
        WidgetId::Focus => "Focus",
        WidgetId::SystemStats => "System stats",
        WidgetId::NetSpeed => "Network speed",
        WidgetId::Battery => "Battery",
        WidgetId::BluetoothBattery => "Bluetooth battery",
        WidgetId::Storage => "Storage",
        WidgetId::Media => "Media",
        WidgetId::Audio => "Audio",
        WidgetId::QuickSettings => "Quick settings",
        WidgetId::KeyboardLayout => "Keyboard layout",
        WidgetId::Screenshot => "Screenshot",
        WidgetId::Tray => "System tray",
    }
}

#[must_use]
pub(crate) const fn widget_description(id: WidgetId) -> &'static str {
    match id {
        WidgetId::Clock => "Two-line clock with date and calendar popover.",
        WidgetId::Weather => "Current temperature, wind speed, and forecast for your chosen city.",
        WidgetId::DayProgress => {
            "Shows how much of today (24h) and this year has elapsed as a 3×10 dot grid."
        }
        WidgetId::Stopwatch => "Live tenths stopwatch with inline controls.",
        WidgetId::Countdown => "Quick countdown timer pill.",
        WidgetId::Focus => "Pomodoro focus session timer with DND option.",
        WidgetId::SystemStats => "Live CPU sparkline and circular RAM gauge.",
        WidgetId::NetSpeed => "Dual-curve download and upload speed graph.",
        WidgetId::Battery => "Circular charge percentage ring gauge.",
        WidgetId::BluetoothBattery => "Connected Bluetooth devices and battery.",
        WidgetId::Storage => "Circular root disk usage ring gauge.",
        WidgetId::Media => "Now Playing card with album art and controls.",
        WidgetId::Audio => "Volume level, mute toggle, and output sink.",
        WidgetId::QuickSettings => "Circular Wi-Fi, Bluetooth, DND & brightness.",
        WidgetId::KeyboardLayout => "One-click keyboard layout switcher keycap.",
        WidgetId::Screenshot => "Region, window, and fullscreen capture pill.",
        WidgetId::Tray => "StatusNotifier background tray items.",
    }
}

#[must_use]
pub(crate) const fn widget_icon_name(id: WidgetId) -> &'static str {
    match id {
        WidgetId::Clock => "preferences-system-time-symbolic",
        WidgetId::Weather => "weather-few-clouds-symbolic",
        WidgetId::DayProgress => "view-grid-symbolic",
        WidgetId::Stopwatch => "alarm-symbolic",
        WidgetId::Countdown => "appointment-soon-symbolic",
        WidgetId::Focus => "emblem-default-symbolic",
        WidgetId::SystemStats => "utilities-system-monitor-symbolic",
        WidgetId::NetSpeed => "network-transmit-receive-symbolic",
        WidgetId::Battery => "battery-good-symbolic",
        WidgetId::BluetoothBattery => "bluetooth-symbolic",
        WidgetId::Storage => "drive-harddisk-symbolic",
        WidgetId::Media => "audio-x-generic-symbolic",
        WidgetId::Audio => "audio-volume-high-symbolic",
        WidgetId::QuickSettings => "preferences-system-symbolic",
        WidgetId::KeyboardLayout => "input-keyboard-symbolic",
        WidgetId::Screenshot => "camera-photo-symbolic",
        WidgetId::Tray => "open-menu-symbolic",
    }
}

/// One-click widget preset bundles offered inside the Widgets settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WidgetPreset {
    Minimal,
    Studio,
    Productivity,
    System,
}

impl WidgetPreset {
    pub(crate) const ALL: [Self; 4] = [
        Self::Minimal,
        Self::Studio,
        Self::Productivity,
        Self::System,
    ];

    #[must_use]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Minimal => "Minimal",
            Self::Studio => "CoolDock Studio",
            Self::Productivity => "Productivity",
            Self::System => "System Monitor",
        }
    }
}

pub(crate) fn apply_widget_preset(config: &mut IskeleConfig, preset: WidgetPreset) {
    let items: &[(WidgetId, bool)] = match preset {
        WidgetPreset::Minimal => &[(WidgetId::QuickSettings, false), (WidgetId::Clock, false)],
        WidgetPreset::Studio => &[
            (WidgetId::Media, false),
            (WidgetId::SystemStats, true),
            (WidgetId::DayProgress, false),
            (WidgetId::QuickSettings, false),
            (WidgetId::Screenshot, false),
            (WidgetId::Clock, false),
        ],
        WidgetPreset::Productivity => &[
            (WidgetId::Media, true),
            (WidgetId::Focus, false),
            (WidgetId::Stopwatch, false),
            (WidgetId::DayProgress, false),
            (WidgetId::Weather, false),
            (WidgetId::Clock, false),
        ],
        WidgetPreset::System => &[
            (WidgetId::SystemStats, false),
            (WidgetId::NetSpeed, false),
            (WidgetId::Battery, false),
            (WidgetId::Storage, false),
            (WidgetId::Audio, false),
            (WidgetId::QuickSettings, false),
            (WidgetId::Clock, false),
        ],
    };
    let enabled: Vec<WidgetPlacement> = items
        .iter()
        .map(|&(id, compact)| WidgetPlacement {
            id,
            enabled: true,
            compact,
            settings: WidgetPlacement::default().settings,
        })
        .collect();
    config.dock_widgets = normalize_dock_widgets(&enabled);
}

/// System shortcuts editable on the Dock Items page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SystemShortcut {
    Launcher,
    DownloadsStack,
    ShowDesktop,
    Trash,
    Expo,
}

#[must_use]
pub(crate) fn has_system_item(config: &IskeleConfig, shortcut: SystemShortcut) -> bool {
    config.pinned_items.iter().any(|item| match shortcut {
        SystemShortcut::Launcher => matches!(item, PinnedItem::Launcher),
        SystemShortcut::DownloadsStack => matches!(item, PinnedItem::FolderStack { .. }),
        SystemShortcut::ShowDesktop => matches!(item, PinnedItem::ShowDesktop),
        SystemShortcut::Trash => matches!(item, PinnedItem::Trash),
        SystemShortcut::Expo => matches!(item, PinnedItem::Expo),
    })
}

pub(crate) fn set_system_item(config: &mut IskeleConfig, shortcut: SystemShortcut, enabled: bool) {
    let matches = |item: &PinnedItem| match shortcut {
        SystemShortcut::Launcher => matches!(item, PinnedItem::Launcher),
        SystemShortcut::DownloadsStack => matches!(item, PinnedItem::FolderStack { .. }),
        SystemShortcut::ShowDesktop => matches!(item, PinnedItem::ShowDesktop),
        SystemShortcut::Trash => matches!(item, PinnedItem::Trash),
        SystemShortcut::Expo => matches!(item, PinnedItem::Expo),
    };
    if !enabled {
        config.pinned_items.retain(|item| !matches(item));
        return;
    }
    if config.pinned_items.iter().any(matches) {
        return;
    }
    match shortcut {
        SystemShortcut::Launcher => config.pinned_items.insert(0, PinnedItem::Launcher),
        SystemShortcut::DownloadsStack => {
            if let Some(dir) = dirs::download_dir().or_else(dirs::home_dir) {
                config.pinned_items.push(PinnedItem::FolderStack {
                    path: dir,
                    label: "Downloads".to_owned(),
                    view_mode: FolderStackViewMode::Grid,
                });
            }
        }
        SystemShortcut::ShowDesktop => config.pinned_items.push(PinnedItem::ShowDesktop),
        SystemShortcut::Trash => config.pinned_items.push(PinnedItem::Trash),
        SystemShortcut::Expo => config.pinned_items.push(PinnedItem::Expo),
    }
}

#[must_use]
pub(crate) fn add_pinned_app(config: &mut IskeleConfig, desktop_id: &str) -> bool {
    let id = desktop_id.trim();
    if id.is_empty()
        || config
            .pinned_items
            .iter()
            .any(|p| matches!(p, PinnedItem::App { desktop_id: existing } if existing == id))
    {
        return false;
    }
    let insert_at = config
        .pinned_items
        .iter()
        .position(|p| matches!(p, PinnedItem::Separator))
        .unwrap_or(config.pinned_items.len());
    config.pinned_items.insert(
        insert_at,
        PinnedItem::App {
            desktop_id: id.to_owned(),
        },
    );
    true
}

#[must_use]
pub(crate) fn remove_pinned_item(config: &mut IskeleConfig, index: usize) -> bool {
    if index >= config.pinned_items.len() {
        return false;
    }
    config.pinned_items.remove(index);
    true
}

/// Top-strip column edited by the settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StripZone {
    Left,
    Center,
    Right,
}

impl StripZone {
    pub(crate) const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    #[must_use]
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
        }
    }

    #[must_use]
    pub(crate) fn widgets(self, config: &IskeleConfig) -> &[WidgetId] {
        match self {
            Self::Left => &config.top_strip.left_widgets,
            Self::Center => &config.top_strip.center_widgets,
            Self::Right => &config.top_strip.right_widgets,
        }
    }

    pub(crate) fn widgets_mut(self, config: &mut IskeleConfig) -> &mut Vec<WidgetId> {
        match self {
            Self::Left => &mut config.top_strip.left_widgets,
            Self::Center => &mut config.top_strip.center_widgets,
            Self::Right => &mut config.top_strip.right_widgets,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlKind {
    Choice,
    Toggle,
    Number,
    Text,
    DockWidgets,
    TopStripZones,
}

macro_rules! define_fields {
    ($($variant:ident => $name:literal, $kind:ident);* $(;)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub(crate) enum FieldId {
            $($variant),*
        }

        impl FieldId {
            pub(crate) const ALL: &'static [Self] = &[$(Self::$variant),*];

            #[must_use]
            pub(crate) const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name),*
                }
            }

            #[must_use]
            pub(crate) const fn kind(self) -> ControlKind {
                match self {
                    $(Self::$variant => ControlKind::$kind),*
                }
            }
        }
    };
}

define_fields! {
    Position => "position", Choice;
    HideMode => "hide_mode", Choice;
    HideForFullscreen => "hide_for_fullscreen", Toggle;
    MultiMonitor => "multi_monitor", Choice;
    ReserveStrut => "reserve_strut", Toggle;
    IconSize => "icon_size", Number;
    IconSpacing => "icon_spacing", Number;
    CornerRadius => "corner_radius", Number;
    MarginEdge => "margin_edge", Number;
    MagnificationEnabled => "magnification_enabled", Toggle;
    MaxScale => "max_scale", Number;
    RadiusPx => "radius_px", Number;
    HoverLift => "hover_lift", Toggle;
    HoverPanel => "hover_panel", Toggle;
    LaunchBounce => "launch_bounce", Toggle;
    RestoreBounce => "restore_bounce", Toggle;
    AttentionBounce => "attention_bounce", Toggle;
    DurationMs => "duration_ms", Number;
    Theme => "theme_id", Choice;
    GlassMode => "glass_mode", Choice;
    Opacity => "opacity", Number;
    BlurRadius => "blur_radius", Number;
    IconPack => "icon_pack", Text;
    WeatherCity => "weather_city", Text;
    DockWidgets => "dock_widgets", DockWidgets;
    TopStripEnabled => "top_strip_enabled", Toggle;
    DynamicIsland => "dynamic_island", Toggle;
    TopStripHeight => "top_strip_height", Number;
    TopStripZones => "top_strip_zones", TopStripZones;
    AutoHideCinnamonPanel => "auto_hide_cinnamon_panel", Toggle;
    RestorePanelOnExit => "restore_panel_on_exit", Toggle;
}

const _: () = {
    assert!(FieldId::ALL.len() == 31);
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct NumberSpec {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub digits: u32,
}

#[must_use]
pub(crate) const fn number_spec(field: FieldId) -> Option<NumberSpec> {
    let spec = match field {
        FieldId::IconSize => NumberSpec {
            min: 16.0,
            max: 128.0,
            step: 1.0,
            digits: 0,
        },
        FieldId::IconSpacing | FieldId::CornerRadius | FieldId::BlurRadius => NumberSpec {
            min: 0.0,
            max: 64.0,
            step: 1.0,
            digits: 0,
        },
        FieldId::MarginEdge => NumberSpec {
            min: 0.0,
            max: 128.0,
            step: 1.0,
            digits: 0,
        },
        FieldId::MaxScale => NumberSpec {
            min: 1.0,
            max: 3.0,
            step: 0.05,
            digits: 2,
        },
        FieldId::RadiusPx => NumberSpec {
            min: 24.0,
            max: 480.0,
            step: 1.0,
            digits: 0,
        },
        FieldId::Opacity => NumberSpec {
            min: 0.0,
            max: 1.0,
            step: 0.01,
            digits: 2,
        },
        FieldId::DurationMs => NumberSpec {
            min: 50.0,
            max: 2000.0,
            step: 10.0,
            digits: 0,
        },
        FieldId::TopStripHeight => NumberSpec {
            min: 16.0,
            max: 80.0,
            step: 1.0,
            digits: 0,
        },
        FieldId::Position
        | FieldId::HideMode
        | FieldId::HideForFullscreen
        | FieldId::MultiMonitor
        | FieldId::ReserveStrut
        | FieldId::MagnificationEnabled
        | FieldId::HoverLift
        | FieldId::HoverPanel
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::Theme
        | FieldId::GlassMode
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripEnabled
        | FieldId::DynamicIsland
        | FieldId::TopStripZones
        | FieldId::AutoHideCinnamonPanel
        | FieldId::RestorePanelOnExit => return None,
    };
    Some(spec)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlSpec {
    pub field: FieldId,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub group: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SectionSpec {
    pub id: &'static str,
    pub sidebar: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub controls: &'static [ControlSpec],
}

const fn spec(
    field: FieldId,
    title: &'static str,
    subtitle: &'static str,
    group: &'static str,
) -> ControlSpec {
    ControlSpec {
        field,
        title,
        subtitle,
        group,
    }
}

const POSITION_CONTROLS: &[ControlSpec] = &[
    spec(
        FieldId::Position,
        "Dock position",
        "Screen edge the dock is anchored to.",
        "",
    ),
    spec(
        FieldId::HideMode,
        "Hide mode",
        "When the dock stays visible.",
        "",
    ),
    spec(
        FieldId::HideForFullscreen,
        "Hide for fullscreen",
        "Hide the dock while the focused window is fullscreen.",
        "",
    ),
    spec(
        FieldId::MultiMonitor,
        "Monitors",
        "Which monitors show a dock.",
        "",
    ),
    spec(
        FieldId::ReserveStrut,
        "Reserve strut",
        "Reserve work area while the dock is visible.",
        "",
    ),
];

const SIZE_CONTROLS: &[ControlSpec] = &[
    spec(
        FieldId::IconSize,
        "Icon size",
        "Base icon size in logical pixels.",
        "Geometry",
    ),
    spec(
        FieldId::IconSpacing,
        "Icon spacing",
        "Gap between icons in logical pixels.",
        "Geometry",
    ),
    spec(
        FieldId::CornerRadius,
        "Corner radius",
        "Corner radius of the dock pill.",
        "Geometry",
    ),
    spec(
        FieldId::MarginEdge,
        "Screen margin",
        "Distance from the screen edge to the dock.",
        "Geometry",
    ),
    spec(
        FieldId::MagnificationEnabled,
        "Magnification",
        "Fisheye scaling around the pointer.",
        "Magnification",
    ),
    spec(
        FieldId::MaxScale,
        "Maximum scale",
        "Largest scale at the pointer.",
        "Magnification",
    ),
    spec(
        FieldId::RadiusPx,
        "Radius",
        "How far magnification reaches, in logical pixels.",
        "Magnification",
    ),
    spec(
        FieldId::HoverLift,
        "Hover lift",
        "Raise an icon while the pointer is over it.",
        "Animation",
    ),
    spec(
        FieldId::HoverPanel,
        "Hover panel",
        "Open the joined panel above a hovered dock icon. Turn this off to keep only hover lift and the name tooltip.",
        "Animation",
    ),
    spec(
        FieldId::LaunchBounce,
        "Launch bounce",
        "Bounce an icon when its app starts.",
        "Animation",
    ),
    spec(
        FieldId::RestoreBounce,
        "Restore bounce",
        "Bounce an icon when its window is restored.",
        "Animation",
    ),
    spec(
        FieldId::AttentionBounce,
        "Attention bounce",
        "Bounce an icon when a window needs attention.",
        "Animation",
    ),
    spec(
        FieldId::DurationMs,
        "Duration",
        "Animation length in milliseconds.",
        "Animation",
    ),
];

const APPEARANCE_CONTROLS: &[ControlSpec] = &[
    spec(
        FieldId::Theme,
        "Theme",
        "Built-in theme from the theme provider.",
        "",
    ),
    spec(
        FieldId::GlassMode,
        "Surface style",
        "Glass (blurred wallpaper), Semi-Matte, or solid Matte.",
        "",
    ),
    spec(
        FieldId::Opacity,
        "Opacity",
        "Dock background opacity, from 0 to 1.",
        "",
    ),
    spec(
        FieldId::BlurRadius,
        "Blur radius",
        "Wallpaper blur radius in pixels.",
        "",
    ),
    spec(
        FieldId::IconPack,
        "Icon pack",
        "Freedesktop icon theme. Leave empty to use the system theme.",
        "",
    ),
];

const WIDGET_CONTROLS: &[ControlSpec] = &[
    spec(
        FieldId::WeatherCity,
        "Weather city",
        "City name for the Weather widget (e.g. Yalova, Istanbul, Ankara).",
        "Weather",
    ),
    spec(
        FieldId::DockWidgets,
        "Dock widgets",
        "Show, compact, and reorder non-AI widgets.",
        "",
    ),
];

const TOP_CONTROLS: &[ControlSpec] = &[
    spec(
        FieldId::TopStripEnabled,
        "Enable top strip",
        "Show the status strip along the top of the screen.",
        "Bar",
    ),
    spec(
        FieldId::DynamicIsland,
        "Dynamic island",
        "Use a compact center capsule for media and alerts.",
        "Bar",
    ),
    spec(
        FieldId::TopStripHeight,
        "Height",
        "Strip height in logical pixels.",
        "Bar",
    ),
    spec(
        FieldId::TopStripZones,
        "Strip widgets",
        "Order widgets on the left, center, and right.",
        "",
    ),
];

const CINNAMON_CONTROLS: &[ControlSpec] = &[
    spec(
        FieldId::AutoHideCinnamonPanel,
        "Hide Cinnamon panel",
        "Temporarily hide Cinnamon's bottom panel while İskele runs.",
        "",
    ),
    spec(
        FieldId::RestorePanelOnExit,
        "Restore panel on exit",
        "Always restore Cinnamon's panel on exit or crash recovery.",
        "",
    ),
];

const SECTIONS: &[SectionSpec] = &[
    SectionSpec {
        id: "position",
        sidebar: "Position",
        title: "Position & Behavior",
        description: "Choose where the dock sits, when it hides, and whether it reserves space.",
        controls: POSITION_CONTROLS,
    },
    SectionSpec {
        id: "size",
        sidebar: "Size",
        title: "Size & Physics",
        description: "Set icon geometry, fisheye magnification, and motion.",
        controls: SIZE_CONTROLS,
    },
    SectionSpec {
        id: "appearance",
        sidebar: "Appearance",
        title: "Appearance",
        description: "Pick a theme, glass surface, and icon pack.",
        controls: APPEARANCE_CONTROLS,
    },
    SectionSpec {
        id: "widgets",
        sidebar: "Widgets",
        title: "Widgets",
        description: "Turn dock widgets on, choose compact mode, and change their order. Only the built-in dock widgets are listed.",
        controls: WIDGET_CONTROLS,
    },
    SectionSpec {
        id: "top-strip",
        sidebar: "Top Strip",
        title: "Top Strip",
        description: "Configure the optional top status strip and the widgets inside it.",
        controls: TOP_CONTROLS,
    },
    SectionSpec {
        id: "cinnamon",
        sidebar: "Cinnamon",
        title: "Cinnamon",
        description: "Control how İskele coexists with the Cinnamon panel.",
        controls: CINNAMON_CONTROLS,
    },
];

#[must_use]
pub(crate) const fn sections() -> &'static [SectionSpec] {
    SECTIONS
}

const POSITION_CHOICES: &[(&str, DockPosition)] = &[
    ("Bottom", DockPosition::Bottom),
    ("Left", DockPosition::Left),
    ("Right", DockPosition::Right),
];

const HIDE_CHOICES: &[(&str, HideMode)] = &[
    ("Always visible", HideMode::AlwaysVisible),
    ("Auto hide", HideMode::AutoHide),
    ("IntelliHide", HideMode::IntelliHide),
];

const MONITOR_CHOICES: &[(&str, MultiMonitorMode)] = &[
    ("Primary monitor", MultiMonitorMode::PrimaryOnly),
    ("All monitors", MultiMonitorMode::AllMonitors),
    ("Active monitor", MultiMonitorMode::ActiveMonitor),
];

const GLASS_CHOICES: &[(&str, GlassMode)] = &[
    ("Glass", GlassMode::Glass),
    ("Semi-Matte", GlassMode::SemiMatte),
    ("Matte", GlassMode::Matte),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThemeChoice {
    pub id: String,
    pub name: String,
}

/// Built-in themes from [`DefaultThemeProvider`], plus `extra_id` when it is not built in.
#[must_use]
pub(crate) fn theme_catalog(extra_id: Option<&str>) -> Vec<ThemeChoice> {
    let mut choices = DefaultThemeProvider
        .builtin_themes()
        .into_iter()
        .map(|theme| ThemeChoice {
            id: theme.id,
            name: theme.name,
        })
        .collect::<Vec<_>>();
    if let Some(extra_id) = extra_id.map(str::trim).filter(|id| !id.is_empty()) {
        if !choices.iter().any(|choice| choice.id == extra_id) {
            choices.push(ThemeChoice {
                id: extra_id.to_owned(),
                name: format!("{extra_id} (custom)"),
            });
        }
    }
    choices
}

#[must_use]
pub(crate) const fn glass_label(mode: GlassMode) -> &'static str {
    match mode {
        GlassMode::Glass => "Glass",
        GlassMode::SemiMatte => "Semi-Matte",
        GlassMode::Matte => "Matte",
    }
}

#[must_use]
pub(crate) fn appearance_summary(config: &IskeleConfig) -> String {
    let catalog = theme_catalog(Some(config.appearance.theme_id.as_str()));
    let name = catalog
        .iter()
        .find(|choice| choice.id == config.appearance.theme_id)
        .map_or(config.appearance.theme_id.as_str(), |choice| {
            choice.name.as_str()
        });
    let glass = glass_label(config.appearance.glass_mode);
    let percent = (config.appearance.opacity.clamp(0.0, 1.0) * 100.0).round();
    format!("{name} · {glass} · {percent:.0}% opacity")
}

#[must_use]
pub(crate) fn preview_css(config: &IskeleConfig) -> Option<String> {
    let provider = DefaultThemeProvider;
    let theme = provider.get_theme(&config.appearance.theme_id)?;
    Some(provider.generate_gtk_css(&theme, &config.appearance))
}

#[must_use]
pub(crate) fn choice_labels(field: FieldId, themes: &[ThemeChoice]) -> Vec<String> {
    match field {
        FieldId::Position => static_labels(POSITION_CHOICES),
        FieldId::HideMode => static_labels(HIDE_CHOICES),
        FieldId::MultiMonitor => static_labels(MONITOR_CHOICES),
        FieldId::GlassMode => static_labels(GLASS_CHOICES),
        FieldId::Theme => themes.iter().map(|choice| choice.name.clone()).collect(),
        FieldId::HideForFullscreen
        | FieldId::ReserveStrut
        | FieldId::IconSize
        | FieldId::IconSpacing
        | FieldId::CornerRadius
        | FieldId::MarginEdge
        | FieldId::MagnificationEnabled
        | FieldId::MaxScale
        | FieldId::RadiusPx
        | FieldId::HoverLift
        | FieldId::HoverPanel
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::DurationMs
        | FieldId::Opacity
        | FieldId::BlurRadius
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripEnabled
        | FieldId::DynamicIsland
        | FieldId::TopStripHeight
        | FieldId::TopStripZones
        | FieldId::AutoHideCinnamonPanel
        | FieldId::RestorePanelOnExit => Vec::new(),
    }
}

#[must_use]
pub(crate) fn choice_index(field: FieldId, config: &IskeleConfig, themes: &[ThemeChoice]) -> u32 {
    match field {
        FieldId::Position => index_of(POSITION_CHOICES, config.position),
        FieldId::HideMode => index_of(HIDE_CHOICES, config.hide_mode),
        FieldId::MultiMonitor => index_of(MONITOR_CHOICES, config.multi_monitor),
        FieldId::GlassMode => index_of(GLASS_CHOICES, config.appearance.glass_mode),
        FieldId::Theme => themes
            .iter()
            .position(|choice| choice.id == config.appearance.theme_id)
            .unwrap_or(0) as u32,
        FieldId::HideForFullscreen
        | FieldId::ReserveStrut
        | FieldId::IconSize
        | FieldId::IconSpacing
        | FieldId::CornerRadius
        | FieldId::MarginEdge
        | FieldId::MagnificationEnabled
        | FieldId::MaxScale
        | FieldId::RadiusPx
        | FieldId::HoverLift
        | FieldId::HoverPanel
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::DurationMs
        | FieldId::Opacity
        | FieldId::BlurRadius
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripEnabled
        | FieldId::DynamicIsland
        | FieldId::TopStripHeight
        | FieldId::TopStripZones
        | FieldId::AutoHideCinnamonPanel
        | FieldId::RestorePanelOnExit => 0,
    }
}

pub(crate) fn set_choice(
    config: &mut IskeleConfig,
    field: FieldId,
    index: usize,
    themes: &[ThemeChoice],
) {
    match field {
        FieldId::Position => {
            if let Some(value) = value_at(POSITION_CHOICES, index) {
                config.position = value;
            }
        }
        FieldId::HideMode => {
            if let Some(value) = value_at(HIDE_CHOICES, index) {
                config.hide_mode = value;
            }
        }
        FieldId::MultiMonitor => {
            if let Some(value) = value_at(MONITOR_CHOICES, index) {
                config.multi_monitor = value;
            }
        }
        FieldId::GlassMode => {
            if let Some(value) = value_at(GLASS_CHOICES, index) {
                config.appearance.glass_mode = value;
            }
        }
        FieldId::Theme => {
            if let Some(choice) = themes.get(index) {
                config.appearance.theme_id.clone_from(&choice.id);
            }
        }
        FieldId::HideForFullscreen
        | FieldId::ReserveStrut
        | FieldId::IconSize
        | FieldId::IconSpacing
        | FieldId::CornerRadius
        | FieldId::MarginEdge
        | FieldId::MagnificationEnabled
        | FieldId::MaxScale
        | FieldId::RadiusPx
        | FieldId::HoverLift
        | FieldId::HoverPanel
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::DurationMs
        | FieldId::Opacity
        | FieldId::BlurRadius
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripEnabled
        | FieldId::DynamicIsland
        | FieldId::TopStripHeight
        | FieldId::TopStripZones
        | FieldId::AutoHideCinnamonPanel
        | FieldId::RestorePanelOnExit => {}
    }
}

#[must_use]
pub(crate) fn toggle_value(config: &IskeleConfig, field: FieldId) -> bool {
    match field {
        FieldId::HideForFullscreen => config.hide_for_fullscreen,
        FieldId::ReserveStrut => config.geometry.reserve_strut,
        FieldId::MagnificationEnabled => config.magnification.enabled,
        FieldId::HoverLift => config.animations.hover_lift,
        FieldId::HoverPanel => config.animations.hover_panel,
        FieldId::LaunchBounce => config.animations.launch_bounce,
        FieldId::RestoreBounce => config.animations.restore_bounce,
        FieldId::AttentionBounce => config.animations.attention_bounce,
        FieldId::TopStripEnabled => config.top_strip.enabled,
        FieldId::DynamicIsland => config.top_strip.dynamic_island,
        FieldId::AutoHideCinnamonPanel => config.cinnamon.auto_hide_cinnamon_panel,
        FieldId::RestorePanelOnExit => config.cinnamon.restore_panel_on_exit,
        FieldId::Position
        | FieldId::HideMode
        | FieldId::MultiMonitor
        | FieldId::IconSize
        | FieldId::IconSpacing
        | FieldId::CornerRadius
        | FieldId::MarginEdge
        | FieldId::MaxScale
        | FieldId::RadiusPx
        | FieldId::DurationMs
        | FieldId::Theme
        | FieldId::GlassMode
        | FieldId::Opacity
        | FieldId::BlurRadius
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripHeight
        | FieldId::TopStripZones => false,
    }
}

pub(crate) fn set_toggle(config: &mut IskeleConfig, field: FieldId, value: bool) {
    match field {
        FieldId::HideForFullscreen => config.hide_for_fullscreen = value,
        FieldId::ReserveStrut => config.geometry.reserve_strut = value,
        FieldId::MagnificationEnabled => config.magnification.enabled = value,
        FieldId::HoverLift => config.animations.hover_lift = value,
        FieldId::HoverPanel => config.animations.hover_panel = value,
        FieldId::LaunchBounce => config.animations.launch_bounce = value,
        FieldId::RestoreBounce => config.animations.restore_bounce = value,
        FieldId::AttentionBounce => config.animations.attention_bounce = value,
        FieldId::TopStripEnabled => config.top_strip.enabled = value,
        FieldId::DynamicIsland => config.top_strip.dynamic_island = value,
        FieldId::AutoHideCinnamonPanel => config.cinnamon.auto_hide_cinnamon_panel = value,
        FieldId::RestorePanelOnExit => config.cinnamon.restore_panel_on_exit = value,
        FieldId::Position
        | FieldId::HideMode
        | FieldId::MultiMonitor
        | FieldId::IconSize
        | FieldId::IconSpacing
        | FieldId::CornerRadius
        | FieldId::MarginEdge
        | FieldId::MaxScale
        | FieldId::RadiusPx
        | FieldId::DurationMs
        | FieldId::Theme
        | FieldId::GlassMode
        | FieldId::Opacity
        | FieldId::BlurRadius
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripHeight
        | FieldId::TopStripZones => {}
    }
}

#[must_use]
pub(crate) fn number_value(config: &IskeleConfig, field: FieldId) -> f64 {
    match field {
        FieldId::IconSize => config.geometry.icon_size,
        FieldId::IconSpacing => config.geometry.icon_spacing,
        FieldId::CornerRadius => config.geometry.corner_radius,
        FieldId::MarginEdge => f64::from(config.geometry.margin_edge),
        FieldId::MaxScale => config.magnification.max_scale,
        FieldId::RadiusPx => config.magnification.radius_px,
        FieldId::Opacity => config.appearance.opacity,
        FieldId::BlurRadius => f64::from(config.appearance.blur_radius),
        FieldId::DurationMs => f64::from(config.animations.duration_ms),
        FieldId::TopStripHeight => f64::from(config.top_strip.height_px),
        FieldId::Position
        | FieldId::HideMode
        | FieldId::HideForFullscreen
        | FieldId::MultiMonitor
        | FieldId::ReserveStrut
        | FieldId::MagnificationEnabled
        | FieldId::HoverLift
        | FieldId::HoverPanel
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::Theme
        | FieldId::GlassMode
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripEnabled
        | FieldId::DynamicIsland
        | FieldId::TopStripZones
        | FieldId::AutoHideCinnamonPanel
        | FieldId::RestorePanelOnExit => 0.0,
    }
}

pub(crate) fn set_number(config: &mut IskeleConfig, field: FieldId, value: f64) {
    let Some(spec) = number_spec(field) else {
        return;
    };
    let value = value.clamp(spec.min, spec.max);
    match field {
        FieldId::IconSize => config.geometry.icon_size = value,
        FieldId::IconSpacing => config.geometry.icon_spacing = value,
        FieldId::CornerRadius => config.geometry.corner_radius = value,
        FieldId::MarginEdge => config.geometry.margin_edge = round_to_i32(value),
        FieldId::MaxScale => config.magnification.max_scale = value,
        FieldId::RadiusPx => config.magnification.radius_px = value,
        FieldId::Opacity => config.appearance.opacity = value,
        FieldId::BlurRadius => config.appearance.blur_radius = round_to_u32(value),
        FieldId::DurationMs => config.animations.duration_ms = round_to_u32(value),
        FieldId::TopStripHeight => config.top_strip.height_px = round_to_u32(value),
        FieldId::Position
        | FieldId::HideMode
        | FieldId::HideForFullscreen
        | FieldId::MultiMonitor
        | FieldId::ReserveStrut
        | FieldId::MagnificationEnabled
        | FieldId::HoverLift
        | FieldId::HoverPanel
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::Theme
        | FieldId::GlassMode
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::DockWidgets
        | FieldId::TopStripEnabled
        | FieldId::DynamicIsland
        | FieldId::TopStripZones
        | FieldId::AutoHideCinnamonPanel
        | FieldId::RestorePanelOnExit => {}
    }
}

#[must_use]
pub(crate) fn icon_pack_text(config: &IskeleConfig) -> String {
    config.appearance.icon_pack.clone().unwrap_or_default()
}

pub(crate) fn set_icon_pack(config: &mut IskeleConfig, text: &str) {
    let trimmed = text.trim();
    config.appearance.icon_pack = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    };
}

#[must_use]
pub(crate) fn weather_city_text(config: &IskeleConfig) -> String {
    config.weather_city.clone()
}

pub(crate) fn set_weather_city(config: &mut IskeleConfig, raw: &str) {
    let trimmed = raw.trim();
    config.weather_city = if trimmed.is_empty() {
        "Istanbul".to_owned()
    } else {
        trimmed.to_owned()
    };
}

/// Keeps the first occurrence of each widget, then appends missing non-AI widgets disabled.
#[must_use]
pub(crate) fn normalize_dock_widgets(widgets: &[WidgetPlacement]) -> Vec<WidgetPlacement> {
    let mut normalized = Vec::with_capacity(NON_AI_WIDGETS.len());
    let mut seen = HashSet::new();
    for widget in widgets {
        if seen.insert(widget.id) {
            normalized.push(widget.clone());
        }
    }
    for id in NON_AI_WIDGETS {
        if seen.insert(*id) {
            normalized.push(WidgetPlacement {
                id: *id,
                enabled: false,
                compact: false,
                ..WidgetPlacement::default()
            });
        }
    }
    normalized
}

pub(crate) fn dedup_zone(zone: &mut Vec<WidgetId>) {
    let mut seen = HashSet::new();
    zone.retain(|id| seen.insert(*id));
}

pub(crate) fn prepare_config(config: &mut IskeleConfig) {
    config.dock_widgets = normalize_dock_widgets(&config.dock_widgets);
    dedup_zone(&mut config.top_strip.left_widgets);
    dedup_zone(&mut config.top_strip.center_widgets);
    dedup_zone(&mut config.top_strip.right_widgets);
}

#[must_use]
pub(crate) fn move_item<T>(items: &mut [T], index: usize, delta: isize) -> bool {
    if delta == 0 || index >= items.len() {
        return false;
    }
    let Some(next) = index.checked_add_signed(delta) else {
        return false;
    };
    if next >= items.len() {
        return false;
    }
    items.swap(index, next);
    true
}

#[must_use]
pub(crate) fn add_zone_widget(zone: &mut Vec<WidgetId>, id: WidgetId) -> bool {
    if zone.contains(&id) {
        return false;
    }
    zone.push(id);
    true
}

#[must_use]
pub(crate) fn remove_zone_widget(zone: &mut Vec<WidgetId>, index: usize) -> bool {
    if index >= zone.len() {
        return false;
    }
    zone.remove(index);
    true
}

#[must_use]
pub(crate) fn widgets_not_in_zone(zone: &[WidgetId]) -> Vec<WidgetId> {
    NON_AI_WIDGETS
        .iter()
        .copied()
        .filter(|id| !zone.contains(id))
        .collect()
}

/// Applies `mutate`, attempts [`iskele_core::config::save_config`], then notifies `on_change`.
///
/// The callback observes the updated config even when the write fails.
pub(crate) fn apply_change(
    config: &mut IskeleConfig,
    path: &Path,
    on_change: Option<&dyn Fn(&IskeleConfig)>,
    mutate: impl FnOnce(&mut IskeleConfig),
) -> iskele_core::Result<()> {
    mutate(config);
    let saved = iskele_core::config::save_config(path, config);
    if let Some(callback) = on_change {
        callback(config);
    }
    saved
}

#[must_use]
pub(crate) fn config_path_or_default(path: Option<PathBuf>) -> PathBuf {
    path.unwrap_or_else(iskele_core::config::default_config_path)
}

fn static_labels<T: Copy>(choices: &[(&str, T)]) -> Vec<String> {
    choices
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

fn index_of<T: Copy + PartialEq>(choices: &[(&str, T)], value: T) -> u32 {
    choices
        .iter()
        .position(|(_, candidate)| *candidate == value)
        .unwrap_or(0) as u32
}

fn value_at<T: Copy>(choices: &[(&str, T)], index: usize) -> Option<T> {
    choices.get(index).map(|(_, value)| *value)
}

fn round_to_i32(value: f64) -> i32 {
    let rounded = value.round();
    if rounded >= f64::from(i32::MAX) {
        i32::MAX
    } else if rounded <= f64::from(i32::MIN) {
        i32::MIN
    } else {
        rounded as i32
    }
}

fn round_to_u32(value: f64) -> u32 {
    let rounded = value.round();
    if rounded <= 0.0 {
        0
    } else if rounded >= f64::from(u16::MAX) {
        u32::from(u16::MAX)
    } else {
        rounded as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn narrow_widths_use_the_top_switcher() {
        assert!(!use_sidebar(640));
        assert!(!use_sidebar(759));
        assert!(use_sidebar(760));
        assert!(use_sidebar(880));
        assert!(use_sidebar(0));
        assert!(use_sidebar(-1));
    }

    #[test]
    fn sections_cover_every_field_once_and_skip_ai() {
        let mut seen = HashSet::new();
        let mut titles = String::new();
        for section in sections() {
            assert!(!section.id.is_empty(), "section id");
            assert!(!section.sidebar.is_empty(), "sidebar");
            titles.push_str(section.title);
            titles.push(' ');
            titles.push_str(section.description);
            titles.push(' ');
            for control in section.controls {
                assert!(
                    seen.insert(control.field),
                    "duplicate {}",
                    control.field.name()
                );
                assert_ne!(control.title, "");
                titles.push_str(control.title);
                titles.push(' ');
                titles.push_str(control.subtitle);
                titles.push(' ');
            }
        }
        assert_eq!(seen.len(), FieldId::ALL.len());
        for field in FieldId::ALL {
            assert!(seen.contains(field), "missing {}", field.name());
        }
        let names: HashSet<&str> = FieldId::ALL.iter().map(|field| field.name()).collect();
        for required in [
            "position",
            "hide_mode",
            "hide_for_fullscreen",
            "multi_monitor",
            "reserve_strut",
            "icon_size",
            "icon_spacing",
            "corner_radius",
            "margin_edge",
            "magnification_enabled",
            "max_scale",
            "radius_px",
            "hover_lift",
            "hover_panel",
            "launch_bounce",
            "restore_bounce",
            "attention_bounce",
            "theme_id",
            "glass_mode",
            "opacity",
            "blur_radius",
            "icon_pack",
            "weather_city",
            "dock_widgets",
            "top_strip_enabled",
            "dynamic_island",
            "top_strip_height",
            "top_strip_zones",
            "auto_hide_cinnamon_panel",
            "restore_panel_on_exit",
        ] {
            assert!(names.contains(required), "missing {required}");
        }
        let haystack = titles.to_ascii_lowercase();
        for banned in ["llm quota", "openai", "chatgpt", "anthropic"] {
            assert!(!haystack.contains(banned), "{banned} leaked into the form");
        }
    }

    #[test]
    fn catalog_labels_are_non_ai_and_unique() {
        let mut seen = HashSet::new();
        assert_ne!(NON_AI_WIDGETS, []);
        for id in NON_AI_WIDGETS {
            assert!(seen.insert(*id), "duplicate {id:?}");
            let label = widget_label(*id);
            assert_ne!(label, "");
            let debug = format!("{id:?}").to_ascii_lowercase();
            assert!(!debug.contains("llm"));
            assert!(!debug.contains("quota"));
            assert!(!debug.contains("openai"));
            assert!(!label.to_ascii_lowercase().contains("openai"));
        }
    }

    #[test]
    fn theme_catalog_follows_the_provider_and_keeps_custom_ids() {
        let provider = DefaultThemeProvider;
        let builtins = provider.builtin_themes();
        let catalog = theme_catalog(None);
        assert_eq!(catalog.len(), builtins.len());
        for (choice, theme) in catalog.iter().zip(builtins.iter()) {
            assert_eq!(choice.id, theme.id);
            assert_eq!(choice.name, theme.name);
        }
        assert!(
            catalog.iter().any(|choice| choice.id == "midnight-glass"),
            "main's default theme should be offered"
        );
        let with_custom = theme_catalog(Some(" studio-custom "));
        assert_eq!(
            with_custom.last().map(|choice| choice.id.as_str()),
            Some("studio-custom")
        );
        assert!(with_custom.last().unwrap().name.contains("custom"));
        let again = theme_catalog(Some("midnight-glass"));
        assert_eq!(again.len(), builtins.len());
    }

    #[test]
    fn appearance_summary_and_preview_use_shipped_themes() {
        let summary = appearance_summary(&IskeleConfig::default());
        assert!(summary.contains("Midnight Glass"), "{summary}");
        assert!(summary.contains("Glass"), "{summary}");
        assert!(summary.contains("78% opacity"), "{summary}");
        let css = preview_css(&IskeleConfig::default()).expect("default theme css");
        assert!(css.contains(".iskele-dock"));
        let mut missing = IskeleConfig::default();
        missing.appearance.theme_id = "not-a-theme".to_owned();
        assert!(preview_css(&missing).is_none());
        assert!(appearance_summary(&missing).contains("not-a-theme (custom)"));
    }

    #[test]
    fn scalar_fields_roundtrip_and_clamp() {
        let mut config = IskeleConfig::default();
        let catalog = theme_catalog(Some("custom-theme"));

        set_choice(&mut config, FieldId::Position, 2, &catalog);
        assert_eq!(config.position, DockPosition::Right);
        assert_eq!(choice_index(FieldId::Position, &config, &catalog), 2);
        set_choice(&mut config, FieldId::Position, 50, &catalog);
        assert_eq!(config.position, DockPosition::Right);

        set_choice(&mut config, FieldId::HideMode, 0, &catalog);
        assert_eq!(config.hide_mode, HideMode::AlwaysVisible);
        set_choice(&mut config, FieldId::MultiMonitor, 2, &catalog);
        assert_eq!(config.multi_monitor, MultiMonitorMode::ActiveMonitor);
        set_choice(&mut config, FieldId::GlassMode, 1, &catalog);
        assert_eq!(config.appearance.glass_mode, GlassMode::SemiMatte);
        set_choice(&mut config, FieldId::GlassMode, 2, &catalog);
        assert_eq!(config.appearance.glass_mode, GlassMode::Matte);

        let custom_index = catalog
            .iter()
            .position(|choice| choice.id == "custom-theme")
            .expect("custom theme");
        set_choice(&mut config, FieldId::Theme, custom_index, &catalog);
        assert_eq!(config.appearance.theme_id, "custom-theme");
        set_choice(&mut config, FieldId::Theme, 0, &catalog);
        assert_eq!(config.appearance.theme_id, catalog[0].id);

        for field in [
            FieldId::HideForFullscreen,
            FieldId::ReserveStrut,
            FieldId::MagnificationEnabled,
            FieldId::HoverLift,
            FieldId::HoverPanel,
            FieldId::LaunchBounce,
            FieldId::RestoreBounce,
            FieldId::AttentionBounce,
            FieldId::TopStripEnabled,
            FieldId::DynamicIsland,
            FieldId::AutoHideCinnamonPanel,
            FieldId::RestorePanelOnExit,
        ] {
            let flipped = !toggle_value(&config, field);
            set_toggle(&mut config, field, flipped);
            assert_eq!(toggle_value(&config, field), flipped);
        }

        set_number(&mut config, FieldId::IconSize, 64.0);
        assert!((number_value(&config, FieldId::IconSize) - 64.0).abs() < 1e-9);
        set_number(&mut config, FieldId::IconSize, 4.0);
        assert!((config.geometry.icon_size - 16.0).abs() < 1e-9);
        set_number(&mut config, FieldId::Opacity, 4.0);
        assert!((config.appearance.opacity - 1.0).abs() < 1e-9);
        set_number(&mut config, FieldId::Opacity, -0.2);
        assert!(config.appearance.opacity.abs() < 1e-9);
        set_number(&mut config, FieldId::MaxScale, 9.0);
        assert!((config.magnification.max_scale - 3.0).abs() < 1e-9);
        set_number(&mut config, FieldId::MarginEdge, 12.0);
        assert_eq!(config.geometry.margin_edge, 12);
        set_number(&mut config, FieldId::BlurRadius, 8.0);
        assert_eq!(config.appearance.blur_radius, 8);
        set_number(&mut config, FieldId::DurationMs, 400.0);
        assert_eq!(config.animations.duration_ms, 400);
        set_number(&mut config, FieldId::TopStripHeight, 36.0);
        assert_eq!(config.top_strip.height_px, 36);
        set_number(&mut config, FieldId::Position, 10.0);
        assert_eq!(config.position, DockPosition::Right);

        set_icon_pack(&mut config, "  Papirus  ");
        assert_eq!(config.appearance.icon_pack.as_deref(), Some("Papirus"));
        assert_eq!(icon_pack_text(&config), "Papirus");
        set_icon_pack(&mut config, " \t ");
        assert_eq!(config.appearance.icon_pack, None);
        assert_eq!(icon_pack_text(&config), "");

        set_weather_city(&mut config, "  Yalova  ");
        assert_eq!(config.weather_city, "Yalova");
        assert_eq!(weather_city_text(&config), "Yalova");
        set_weather_city(&mut config, "   ");
        assert_eq!(config.weather_city, "Istanbul");
    }

    #[test]
    fn normalize_preserves_order_flags_and_drops_duplicates() {
        let kept = WidgetPlacement {
            id: WidgetId::Tray,
            enabled: true,
            compact: true,
            settings: WidgetPlacement::default().settings,
        };
        let normalized = normalize_dock_widgets(std::slice::from_ref(&kept));
        assert_eq!(normalized.len(), NON_AI_WIDGETS.len());
        assert_eq!(normalized[0].id, WidgetId::Tray);
        assert!(normalized[0].enabled);
        assert!(normalized[0].compact);
        assert_eq!(normalized[0].settings, kept.settings);
        assert_eq!(normalized[1].id, WidgetId::Clock);
        assert!(!normalized[1].enabled);
        let mut seen = HashSet::new();
        for widget in &normalized {
            assert!(seen.insert(widget.id));
            assert!(NON_AI_WIDGETS.contains(&widget.id));
        }

        let duplicate = [
            WidgetPlacement {
                id: WidgetId::Clock,
                enabled: true,
                compact: false,
                settings: WidgetPlacement::default().settings,
            },
            WidgetPlacement {
                id: WidgetId::Clock,
                enabled: false,
                compact: true,
                settings: WidgetPlacement::default().settings,
            },
        ];
        let normalized = normalize_dock_widgets(&duplicate);
        assert!(normalized[0].enabled);
        assert!(!normalized[0].compact);
    }

    #[test]
    fn move_item_rejects_ends_and_swaps_neighbors() {
        let mut items = vec!["a", "b", "c"];
        assert!(!move_item(&mut items, 0, -1));
        assert!(!move_item(&mut items, 2, 1));
        assert!(!move_item(&mut items, 1, 0));
        assert!(!move_item(&mut items, 9, -1));
        assert!(move_item(&mut items, 0, 1));
        assert_eq!(items, ["b", "a", "c"]);
    }

    #[test]
    fn zones_add_remove_reorder_and_skip_duplicates() {
        let mut zone = vec![WidgetId::Clock, WidgetId::Media];
        assert!(!add_zone_widget(&mut zone, WidgetId::Clock));
        assert!(add_zone_widget(&mut zone, WidgetId::Weather));
        assert_eq!(
            zone,
            vec![WidgetId::Clock, WidgetId::Media, WidgetId::Weather]
        );
        assert!(move_item(&mut zone, 2, -1));
        assert_eq!(zone[1], WidgetId::Weather);
        assert!(remove_zone_widget(&mut zone, 1));
        assert!(!zone.contains(&WidgetId::Weather));
        assert!(!remove_zone_widget(&mut zone, 10));
        let available = widgets_not_in_zone(&zone);
        assert!(!available.contains(&WidgetId::Clock));
        assert!(available.contains(&WidgetId::Weather));
        assert_eq!(available.len(), NON_AI_WIDGETS.len() - zone.len());

        let mut messy = vec![WidgetId::Audio, WidgetId::Audio, WidgetId::Tray];
        dedup_zone(&mut messy);
        assert_eq!(messy, vec![WidgetId::Audio, WidgetId::Tray]);
    }

    #[test]
    fn explicit_config_path_overrides_the_default() {
        let custom = PathBuf::from("/tmp/iskele-settings-custom.toml");
        assert_eq!(config_path_or_default(Some(custom.clone())), custom);
        assert_eq!(
            config_path_or_default(None),
            iskele_core::config::default_config_path()
        );
    }

    #[test]
    fn apply_change_saves_and_notifies() {
        let dir = TempDir::new();
        let path = dir.path.join("config.toml");
        let mut config = IskeleConfig::default();
        prepare_config(&mut config);
        let first = config.dock_widgets[0].id;
        let notified = Rc::new(Cell::new(false));
        let flag = Rc::clone(&notified);
        apply_change(
            &mut config,
            &path,
            Some(&|updated| {
                flag.set(updated.dock_widgets[0].id != first);
            }),
            |updated| {
                assert!(move_item(&mut updated.dock_widgets, 0, 1));
                updated.position = DockPosition::Left;
            },
        )
        .expect("save");
        assert!(notified.get());
        assert_eq!(config.position, DockPosition::Left);
        assert_ne!(config.dock_widgets[0].id, first);
        let loaded = iskele_core::config::load_config(&path).expect("reload");
        assert_eq!(loaded.position, DockPosition::Left);
        assert_eq!(loaded.dock_widgets[0].id, config.dock_widgets[0].id);
    }

    #[test]
    fn widget_presets_and_system_items_work_cleanly() {
        let mut cfg = IskeleConfig::default();
        apply_widget_preset(&mut cfg, WidgetPreset::Studio);
        let enabled_ids: Vec<WidgetId> = cfg
            .dock_widgets
            .iter()
            .filter(|w| w.enabled)
            .map(|w| w.id)
            .collect();
        assert_eq!(
            enabled_ids,
            vec![
                WidgetId::Media,
                WidgetId::SystemStats,
                WidgetId::DayProgress,
                WidgetId::QuickSettings,
                WidgetId::Screenshot,
                WidgetId::Clock,
            ]
        );
        assert_eq!(cfg.dock_widgets.len(), NON_AI_WIDGETS.len());

        for id in NON_AI_WIDGETS {
            assert_ne!(widget_description(*id), "");
            assert_ne!(widget_icon_name(*id), "");
        }

        assert!(add_pinned_app(&mut cfg, "firefox.desktop"));
        assert!(!add_pinned_app(&mut cfg, "firefox.desktop"));
        set_system_item(&mut cfg, SystemShortcut::Expo, true);
        assert!(has_system_item(&cfg, SystemShortcut::Expo));
        set_system_item(&mut cfg, SystemShortcut::Expo, false);
        assert!(!has_system_item(&cfg, SystemShortcut::Expo));
    }

    #[test]
    fn apply_change_notifies_when_the_path_cannot_be_written() {
        let dir = TempDir::new();
        let blocker = dir.path.join("not-a-directory");
        std::fs::write(&blocker, b"x").expect("blocker");
        let path = blocker.join("config.toml");
        let mut config = IskeleConfig::default();
        let notified = Rc::new(Cell::new(false));
        let flag = Rc::clone(&notified);
        let error = apply_change(
            &mut config,
            &path,
            Some(&|_updated| flag.set(true)),
            |updated| updated.hide_for_fullscreen = false,
        );
        assert!(error.is_err());
        assert!(!config.hide_for_fullscreen);
        assert!(notified.get());
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "iskele-settings-ui-{}-{}",
                std::process::id(),
                unique_nonce()
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn unique_nonce() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos() as u64);
        time.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}
