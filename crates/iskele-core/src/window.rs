//! X11 window, monitor, and shell abstraction contracts.

use crate::config::DockPosition;
use crate::error::Result;
use serde::{Deserialize, Serialize};

/// Opaque X11 window handle (`xcb_window_t` / `Window`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WindowId(pub u32);

/// Screen-space axis-aligned rectangle in physical/logical X11 coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// Returns the right edge (`x + width`).
    pub fn right(self) -> i32 {
        self.x.saturating_add_unsigned(self.width)
    }

    /// Returns the bottom edge (`y + height`).
    pub fn bottom(self) -> i32 {
        self.y.saturating_add_unsigned(self.height)
    }

    /// Returns `true` if `(px, py)` lies inside `[x, right) x [y, bottom)`.
    pub fn contains_point(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    /// Returns `true` if `self` and `other` have non-empty area overlap.
    pub fn intersects(self, other: Self) -> bool {
        self.width > 0
            && self.height > 0
            && other.width > 0
            && other.height > 0
            && self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }
}

/// Physical monitor geometry reported by `XRandR`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub name: String,
    pub geometry: Rect,
    pub work_area: Rect,
    pub scale_factor: f64,
    pub is_primary: bool,
}

/// EWMH state flags for a tracked top-level window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct WindowState {
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub urgent: bool,
    pub skip_taskbar: bool,
    pub sticky: bool,
}

/// Metadata for a tracked X11 client window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: WindowId,
    pub title: String,
    pub wm_class: String,
    pub wm_instance: String,
    pub pid: Option<u32>,
    pub desktop_id: Option<String>,
    pub geometry: Rect,
    pub monitor_name: Option<String>,
    pub state: WindowState,
    pub is_active: bool,
}

/// Asynchronous events emitted by the X11 window tracker.
#[derive(Debug, Clone, PartialEq)]
pub enum WindowEvent {
    Snapshot(Vec<WindowInfo>),
    Opened(WindowInfo),
    Closed(WindowId),
    Updated(WindowInfo),
    ActiveChanged(Option<WindowId>),
    MonitorsChanged(Vec<MonitorInfo>),
    DesktopShowingChanged(bool),
}

/// Raw RGBA8888 thumbnail image captured via `XComposite`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Read-only view over X11 windows and monitors.
pub trait WindowTracker: Send {
    /// Returns the latest snapshot of tracked client windows.
    fn windows(&self) -> Result<Vec<WindowInfo>>;

    /// Returns currently connected monitors.
    fn monitors(&self) -> Result<Vec<MonitorInfo>>;

    /// Drains pending X11 events since the previous poll.
    fn poll_events(&mut self) -> Result<Vec<WindowEvent>>;
}

/// Mutating X11 shell operations performed on behalf of the dock UI.
pub trait DockShell: Send {
    /// Focuses and raises `window` on its workspace.
    fn focus_window(&self, window: WindowId) -> Result<()>;

    /// Minimizes (iconifies) `window`.
    fn minimize_window(&self, window: WindowId) -> Result<()>;

    /// Requests graceful close via `_NET_CLOSE_WINDOW`.
    fn close_window(&self, window: WindowId) -> Result<()>;

    /// Toggles `_NET_SHOWING_DESKTOP`.
    fn toggle_show_desktop(&self) -> Result<()>;

    /// Captures a scaled RGBA thumbnail of `window` via `XComposite`.
    fn capture_preview(
        &self,
        window: WindowId,
        max_width: u32,
        max_height: u32,
    ) -> Result<PreviewImage>;

    /// Configures `_NET_WM_STRUT_PARTIAL` for the dock window on `monitor`.
    fn set_dock_strut(
        &self,
        dock_window: WindowId,
        monitor: &MonitorInfo,
        position: DockPosition,
        thickness: u32,
    ) -> Result<()>;

    /// Updates the clickable `XShape` input rectangles of `dock_window`.
    fn set_input_rects(&self, dock_window: WindowId, rects: &[Rect]) -> Result<()>;
}
