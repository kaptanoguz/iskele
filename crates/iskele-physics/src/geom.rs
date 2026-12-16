//! Monitor placement and IntelliHide overlap tests.
//!
//! Coordinates match [`iskele_core::MonitorInfo::geometry`] (X11 pixels). The
//! dock is centered on the chosen edge of that monitor, including monitors
//! whose origin is not `(0, 0)`.

use iskele_core::{DockPosition, MonitorInfo, Rect, WindowInfo};

/// Places the dock bounds on `monitor`.
///
/// `main_length` runs along the dock axis and `cross_size` is the thickness
/// sticking out from the edge. `margin_edge` is the gap between the screen
/// edge and the dock; negative margins are treated as zero. The rectangle is
/// clamped so it stays inside the monitor.
#[must_use]
pub fn dock_bounds(
    monitor: &MonitorInfo,
    position: DockPosition,
    margin_edge: i32,
    main_length: f64,
    cross_size: f64,
) -> Rect {
    let geometry = monitor.geometry;
    let (along, across) = match position {
        DockPosition::Bottom => (geometry.width, geometry.height),
        DockPosition::Left | DockPosition::Right => (geometry.height, geometry.width),
    };
    let length = positive_px(main_length).min(along);
    let thickness = positive_px(cross_size).min(across);
    let margin = fitted_margin(margin_edge, across, thickness);

    match position {
        DockPosition::Bottom => {
            let x = center_origin(geometry.x, geometry.width, length);
            let y = inset_before(geometry.bottom(), margin, thickness);
            Rect {
                x: clamp_start(x, geometry.x, geometry.width, length),
                y: clamp_start(y, geometry.y, geometry.height, thickness),
                width: length,
                height: thickness,
            }
        }
        DockPosition::Left => {
            let x = geometry.x.saturating_add(as_i32(margin));
            let y = center_origin(geometry.y, geometry.height, length);
            Rect {
                x: clamp_start(x, geometry.x, geometry.width, thickness),
                y: clamp_start(y, geometry.y, geometry.height, length),
                width: thickness,
                height: length,
            }
        }
        DockPosition::Right => {
            let x = inset_before(geometry.right(), margin, thickness);
            let y = center_origin(geometry.y, geometry.height, length);
            Rect {
                x: clamp_start(x, geometry.x, geometry.width, thickness),
                y: clamp_start(y, geometry.y, geometry.height, length),
                width: thickness,
                height: length,
            }
        }
    }
}

/// Returns whether IntelliHide should hide the dock.
///
/// A window counts when it is neither minimized nor `skip_taskbar`, and it
/// either overlaps `dock` or is fullscreen on `monitor`. Fullscreen windows
/// with `monitor_name` set are attributed by that name; others fall back to
/// intersecting the monitor geometry.
#[must_use]
pub fn intellihide_should_hide(dock: Rect, monitor: &MonitorInfo, windows: &[WindowInfo]) -> bool {
    windows.iter().any(|window| {
        counts_for_hide(window)
            && (window.geometry.intersects(dock) || fullscreen_on_monitor(window, monitor))
    })
}

fn counts_for_hide(window: &WindowInfo) -> bool {
    !window.state.minimized && !window.state.skip_taskbar
}

fn fullscreen_on_monitor(window: &WindowInfo, monitor: &MonitorInfo) -> bool {
    if !window.state.fullscreen {
        return false;
    }
    match &window.monitor_name {
        Some(name) => name == &monitor.name,
        None => window.geometry.intersects(monitor.geometry),
    }
}

fn positive_px(value: f64) -> u32 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    let rounded = value.round();
    // Every `u32` is exactly representable in `f64`.
    if rounded >= f64::from(u32::MAX) {
        return u32::MAX;
    }
    // `rounded` is finite, non-negative, and strictly below `u32::MAX`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        rounded as u32
    }
}

fn fitted_margin(margin_edge: i32, across: u32, thickness: u32) -> u32 {
    let margin = u32::try_from(margin_edge.max(0)).unwrap_or(u32::MAX);
    margin.min(across.saturating_sub(thickness))
}

fn center_origin(origin: i32, span: u32, length: u32) -> i32 {
    let offset = span.saturating_sub(length) / 2;
    origin.saturating_add(as_i32(offset))
}

fn inset_before(end: i32, margin: u32, thickness: u32) -> i32 {
    end.saturating_sub(as_i32(margin.saturating_add(thickness)))
}

fn clamp_start(start: i32, origin: i32, span: u32, size: u32) -> i32 {
    let end = origin.saturating_add(as_i32(span));
    let latest = end.saturating_sub(as_i32(size));
    if latest < origin {
        origin
    } else {
        start.clamp(origin, latest)
    }
}

fn as_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iskele_core::{WindowId, WindowState};

    fn monitor(name: &str, x: i32, y: i32, width: u32, height: u32) -> MonitorInfo {
        MonitorInfo {
            name: name.to_owned(),
            geometry: Rect {
                x,
                y,
                width,
                height,
            },
            work_area: Rect {
                x,
                y: y + 40,
                width,
                height: height.saturating_sub(40),
            },
            scale_factor: 1.0,
            is_primary: x == 0 && y == 0,
        }
    }

    fn window(geometry: Rect, monitor_name: Option<&str>, state: WindowState) -> WindowInfo {
        WindowInfo {
            id: WindowId(1),
            title: "win".to_owned(),
            wm_class: "App".to_owned(),
            wm_instance: "app".to_owned(),
            pid: None,
            desktop_id: None,
            geometry,
            monitor_name: monitor_name.map(str::to_owned),
            state,
            is_active: false,
        }
    }

    #[test]
    fn places_dock_on_each_edge_and_secondary_monitor() {
        let primary = monitor("HDMI-1", 0, 0, 1920, 1080);
        let bottom = dock_bounds(&primary, DockPosition::Bottom, 10, 400.0, 68.0);
        assert_eq!(
            bottom,
            Rect {
                x: 760,
                y: 1002,
                width: 400,
                height: 68,
            }
        );

        let left = dock_bounds(&primary, DockPosition::Left, 10, 400.0, 68.0);
        assert_eq!(
            left,
            Rect {
                x: 10,
                y: 340,
                width: 68,
                height: 400,
            }
        );

        let right = dock_bounds(&primary, DockPosition::Right, 10, 400.0, 68.0);
        assert_eq!(
            right,
            Rect {
                x: 1842,
                y: 340,
                width: 68,
                height: 400,
            }
        );

        // Work area is inset, but the floating dock anchors to the full geometry.
        let shifted = monitor("DP-2", 1920, 100, 1920, 1080);
        let secondary = dock_bounds(&shifted, DockPosition::Bottom, 10, 400.0, 68.0);
        assert_eq!(secondary.x, 1920 + 760);
        assert_eq!(secondary.y, 100 + 1080 - 10 - 68);

        let odd = dock_bounds(&primary, DockPosition::Bottom, 0, 401.0, 10.0);
        assert_eq!(odd.x, 759);
        assert_eq!(odd.width, 401);
    }

    #[test]
    fn clamps_margin_and_oversize_docks_inside_the_monitor() {
        let primary = monitor("HDMI-1", 0, 0, 1920, 1080);
        let flushed = dock_bounds(&primary, DockPosition::Bottom, 5_000, 400.0, 68.0);
        assert_eq!(flushed.y, 0);
        assert_eq!(flushed.x, 760);
        assert!(flushed.bottom() <= primary.geometry.bottom());

        let negative = dock_bounds(&primary, DockPosition::Left, -20, 100.0, 40.0);
        assert_eq!(negative.x, 0);

        let wide = dock_bounds(&primary, DockPosition::Bottom, 10, 10_000.0, 4_000.0);
        assert_eq!(wide.x, 0);
        assert_eq!(wide.width, 1920);
        assert_eq!(wide.height, 1080);
        assert_eq!(wide.y, 0);

        let degenerate = dock_bounds(&primary, DockPosition::Right, 4, f64::NAN, f64::INFINITY);
        assert_eq!(degenerate.width, 0);
        assert_eq!(degenerate.height, 0);
    }

    #[test]
    fn intellihide_detects_overlap_and_fullscreen_only() {
        let screen = monitor("HDMI-1", 0, 0, 1920, 1080);
        let dock = dock_bounds(&screen, DockPosition::Bottom, 10, 400.0, 68.0);
        let other = monitor("DP-2", 1920, 0, 1920, 1080);

        let overlapping = Rect {
            x: 800,
            y: 1000,
            width: 200,
            height: 80,
        };
        assert!(overlapping.intersects(dock));

        assert!(intellihide_should_hide(
            dock,
            &screen,
            &[window(overlapping, Some("HDMI-1"), WindowState::default())]
        ));

        let minimized = WindowState {
            minimized: true,
            ..WindowState::default()
        };
        assert!(!intellihide_should_hide(
            dock,
            &screen,
            &[window(overlapping, Some("HDMI-1"), minimized)]
        ));

        let skip = WindowState {
            skip_taskbar: true,
            ..WindowState::default()
        };
        assert!(!intellihide_should_hide(
            dock,
            &screen,
            &[window(overlapping, Some("HDMI-1"), skip)]
        ));

        let away = Rect {
            x: 100,
            y: 100,
            width: 200,
            height: 200,
        };
        assert!(!away.intersects(dock));
        assert!(!intellihide_should_hide(
            dock,
            &screen,
            &[window(away, Some("HDMI-1"), WindowState::default())]
        ));

        // Fullscreen on this monitor hides even when the reported geometry misses the dock.
        let fullscreen = WindowState {
            fullscreen: true,
            ..WindowState::default()
        };
        assert!(intellihide_should_hide(
            dock,
            &screen,
            &[window(away, Some("HDMI-1"), fullscreen)]
        ));

        // Unnamed fullscreen windows are attributed by monitor intersection.
        assert!(intellihide_should_hide(
            dock,
            &screen,
            &[window(away, None, fullscreen)]
        ));

        assert!(!intellihide_should_hide(
            dock,
            &screen,
            &[window(away, Some("DP-2"), fullscreen)]
        ));

        let minimized_full = WindowState {
            fullscreen: true,
            minimized: true,
            ..WindowState::default()
        };
        assert!(!intellihide_should_hide(
            dock,
            &screen,
            &[window(away, Some("HDMI-1"), minimized_full)]
        ));

        assert!(!intellihide_should_hide(dock, &screen, &[]));

        // A window on the other monitor does not hide this dock unless it overlaps it.
        let foreign = Rect {
            x: 2000,
            y: 100,
            width: 400,
            height: 400,
        };
        assert!(!foreign.intersects(dock));
        assert!(!intellihide_should_hide(
            dock,
            &other,
            &[window(foreign, Some("DP-2"), WindowState::default())]
        ));
    }
}
