//! Shared contracts, configuration schema, and domain models for **İskele**.
//!
//! This crate intentionally has **zero** GTK4 or X11 dependencies so that all
//! backend crates (`iskele-physics`, `iskele-desktop`, `iskele-widgets`,
//! `iskele-theme`) and platform crates (`iskele-x11`, `iskele-ui`) can share a
//! single stable API surface.

pub mod config;
pub mod desktop;
pub mod error;
pub mod physics;
pub mod theme;
pub mod widget;
pub mod window;

pub use config::{
    AnimationConfig, AppearanceConfig, CinnamonIntegrationConfig, DockGeometryConfig, DockPosition,
    FolderStackViewMode, GlassMode, HideMode, IskeleConfig, MagnificationConfig, MultiMonitorMode,
    PinnedItem, TopStripConfig, WidgetPlacement,
};
pub use desktop::{
    DesktopAction, DesktopApp, DesktopRepository, IconResolver, RecentFile, StackEntry,
    TrashService, TrashState,
};
pub use error::{IskeleError, Result};
pub use physics::{
    DockLayoutOutput, IconSlotInput, IconSlotLayout, MagnificationEngine, SpringState,
};
pub use theme::{ThemeDefinition, ThemePalette, ThemeProvider, ThemeTokens};
pub use widget::{
    AudioSinkInfo, AudioSnapshot, BatterySnapshot, BatteryStatus, BluetoothBatterySnapshot,
    BluetoothDeviceBattery, ClockSnapshot, CountdownSnapshot, DayProgressSnapshot, FocusPhase,
    FocusSnapshot, KeyboardLayoutSnapshot, MediaPlaybackStatus, MediaSnapshot, NetSpeedSnapshot,
    QuickSettingsSnapshot, ScreenshotMode, ScreenshotSnapshot, StopwatchSnapshot, StorageMount,
    StorageSnapshot, TrayItem, TraySnapshot, WeatherForecastDay, WeatherSnapshot, WidgetAction,
    WidgetId, WidgetProvider, WidgetSnapshot,
};
pub use window::{
    DockShell, MonitorInfo, PreviewImage, Rect, WindowEvent, WindowId, WindowInfo, WindowState,
    WindowTracker,
};
