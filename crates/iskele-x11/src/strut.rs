//! `_NET_WM_STRUT_PARTIAL`, dock window type/state, and `XShape` input-region helpers.

use crate::atoms::Atoms;
use crate::monitors::map_x11_err;
use iskele_core::{DockPosition, MonitorInfo, Rect, Result, WindowId};
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as ShapeExt, SK};
use x11rb::protocol::xproto::{
    AtomEnum, ClipOrdering, ConfigureWindowAux, ConnectionExt as XprotoExt, PropMode, Rectangle,
    Screen, Window,
};
use x11rb::wrapper::ConnectionExt as WrapperExt;

/// Computes the 12-element `_NET_WM_STRUT_PARTIAL` array for a dock on `monitor`.
///
/// Indices:
/// 0: left, 1: right, 2: top, 3: bottom,
/// 4..5: left_start_y..left_end_y,
/// 6..7: right_start_y..right_end_y,
/// 8..9: top_start_x..top_end_x,
/// 10..11: bottom_start_x..bottom_end_x.
pub fn compute_strut_partial(
    monitor: &MonitorInfo,
    screen_w: u32,
    screen_h: u32,
    position: DockPosition,
    thickness: u32,
) -> [u32; 12] {
    if thickness == 0 {
        return [0; 12];
    }

    let gx = u32::try_from(monitor.geometry.x.max(0)).unwrap_or(0);
    let gy = u32::try_from(monitor.geometry.y.max(0)).unwrap_or(0);
    let gw = monitor.geometry.width;
    let gh = monitor.geometry.height;

    let mon_right = gx.saturating_add(gw);
    let mon_bottom = gy.saturating_add(gh);
    let end_x = mon_right.saturating_sub(1);
    let end_y = mon_bottom.saturating_sub(1);

    let mut strut = [0_u32; 12];
    match position {
        DockPosition::Bottom => {
            let from_screen_bottom = screen_h.saturating_sub(mon_bottom);
            strut[3] = from_screen_bottom.saturating_add(thickness);
            strut[10] = gx;
            strut[11] = end_x;
        }
        DockPosition::Left => {
            strut[0] = gx.saturating_add(thickness);
            strut[4] = gy;
            strut[5] = end_y;
        }
        DockPosition::Right => {
            let from_screen_right = screen_w.saturating_sub(mon_right);
            strut[1] = from_screen_right.saturating_add(thickness);
            strut[6] = gy;
            strut[7] = end_y;
        }
    }
    strut
}

/// Computes `_NET_WM_STRUT_PARTIAL` for an optional top status strip on `monitor`.
pub fn compute_top_strip_strut(monitor: &MonitorInfo, height: u32) -> [u32; 12] {
    if height == 0 {
        return [0; 12];
    }
    let gx = u32::try_from(monitor.geometry.x.max(0)).unwrap_or(0);
    let gy = u32::try_from(monitor.geometry.y.max(0)).unwrap_or(0);
    let end_x = gx.saturating_add(monitor.geometry.width).saturating_sub(1);

    let mut strut = [0_u32; 12];
    strut[2] = gy.saturating_add(height);
    strut[8] = gx;
    strut[9] = end_x;
    strut
}

/// Marks an X11 window as a sticky, always-on-top, skip-taskbar/pager dock.
pub fn configure_dock_window<C: Connection>(
    conn: &C,
    atoms: &Atoms,
    dock_window: WindowId,
) -> Result<()> {
    let win: Window = dock_window.0;
    let window_type = [atoms._NET_WM_WINDOW_TYPE_DOCK];
    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms._NET_WM_WINDOW_TYPE,
        AtomEnum::ATOM,
        &window_type,
    )
    .map_err(|e| map_x11_err("set _NET_WM_WINDOW_TYPE", e))?;

    let states = [
        atoms._NET_WM_STATE_STICKY,
        atoms._NET_WM_STATE_ABOVE,
        atoms._NET_WM_STATE_SKIP_TASKBAR,
        atoms._NET_WM_STATE_SKIP_PAGER,
    ];
    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms._NET_WM_STATE,
        AtomEnum::ATOM,
        &states,
    )
    .map_err(|e| map_x11_err("set _NET_WM_STATE", e))?;

    let all_desktops = [0xFFFF_FFFF_u32];
    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms._NET_WM_DESKTOP,
        AtomEnum::CARDINAL,
        &all_desktops,
    )
    .map_err(|e| map_x11_err("set _NET_WM_DESKTOP", e))?;

    conn.flush()
        .map_err(|e| map_x11_err("flush configure_dock_window", e))?;
    Ok(())
}

/// Applies `_NET_WM_STRUT_PARTIAL` and legacy `_NET_WM_STRUT` for the dock window.
pub fn apply_dock_strut<C: Connection>(
    conn: &C,
    atoms: &Atoms,
    screen: &Screen,
    dock_window: WindowId,
    monitor: &MonitorInfo,
    position: DockPosition,
    thickness: u32,
) -> Result<()> {
    let strut = compute_strut_partial(
        monitor,
        u32::from(screen.width_in_pixels),
        u32::from(screen.height_in_pixels),
        position,
        thickness,
    );
    write_strut(conn, atoms, dock_window.0, &strut)
}

/// Applies `_NET_WM_STRUT_PARTIAL` and `_NET_WM_STRUT` for a top status strip window.
pub fn apply_top_strip_strut<C: Connection>(
    conn: &C,
    atoms: &Atoms,
    strip_window: WindowId,
    monitor: &MonitorInfo,
    height: u32,
) -> Result<()> {
    let strut = compute_top_strip_strut(monitor, height);
    write_strut(conn, atoms, strip_window.0, &strut)
}

fn write_strut<C: Connection>(
    conn: &C,
    atoms: &Atoms,
    win: Window,
    strut: &[u32; 12],
) -> Result<()> {
    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms._NET_WM_STRUT_PARTIAL,
        AtomEnum::CARDINAL,
        strut,
    )
    .map_err(|e| map_x11_err("set _NET_WM_STRUT_PARTIAL", e))?;

    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms._NET_WM_STRUT,
        AtomEnum::CARDINAL,
        &strut[..4],
    )
    .map_err(|e| map_x11_err("set _NET_WM_STRUT", e))?;

    conn.flush().map_err(|e| map_x11_err("flush strut", e))?;
    Ok(())
}

/// Restricts the clickable input region of `dock_window` via `XShape` so margins pass clicks through.
pub fn apply_input_rects<C: Connection>(
    conn: &C,
    dock_window: WindowId,
    rects: &[Rect],
) -> Result<()> {
    let xrects: Vec<Rectangle> = rects
        .iter()
        .map(|r| Rectangle {
            x: i16::try_from(r.x).unwrap_or(0),
            y: i16::try_from(r.y).unwrap_or(0),
            width: u16::try_from(r.width).unwrap_or(u16::MAX),
            height: u16::try_from(r.height).unwrap_or(u16::MAX),
        })
        .collect();

    conn.shape_rectangles(
        shape::SO::SET,
        SK::INPUT,
        ClipOrdering::UNSORTED,
        dock_window.0,
        0,
        0,
        &xrects,
    )
    .map_err(|e| map_x11_err("shape_rectangles", e))?;

    conn.flush()
        .map_err(|e| map_x11_err("flush shape_rectangles", e))?;
    Ok(())
}

/// Moves and resizes an X11 window to `rect` in screen coordinates.
pub fn move_resize_window<C: Connection>(conn: &C, window: WindowId, rect: Rect) -> Result<()> {
    let aux = ConfigureWindowAux::new()
        .x(rect.x)
        .y(rect.y)
        .width(rect.width.max(1))
        .height(rect.height.max(1));
    conn.configure_window(window.0, &aux)
        .map_err(|e| map_x11_err("configure_window", e))?;
    conn.flush()
        .map_err(|e| map_x11_err("flush configure_window", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(x: i32, y: i32, width: u32, height: u32) -> MonitorInfo {
        let geometry = Rect {
            x,
            y,
            width,
            height,
        };
        MonitorInfo {
            name: "test".to_owned(),
            geometry,
            work_area: geometry,
            scale_factor: 1.0,
            is_primary: true,
        }
    }

    #[test]
    fn strut_bottom_left_right_and_zero() {
        let m = mon(0, 0, 2520, 1680);
        assert_eq!(
            compute_strut_partial(&m, 2520, 1680, DockPosition::Bottom, 72),
            [0, 0, 0, 72, 0, 0, 0, 0, 0, 0, 0, 2519]
        );
        assert_eq!(
            compute_strut_partial(&m, 2520, 1680, DockPosition::Left, 68),
            [68, 0, 0, 0, 0, 1679, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            compute_strut_partial(&m, 2520, 1680, DockPosition::Right, 68),
            [0, 68, 0, 0, 0, 0, 0, 1679, 0, 0, 0, 0]
        );
        assert_eq!(
            compute_strut_partial(&m, 2520, 1680, DockPosition::Bottom, 0),
            [0; 12]
        );
    }

    #[test]
    fn strut_handles_multi_monitor_offsets() {
        // Secondary monitor stacked/offset next to a taller primary screen.
        let right_mon = mon(1920, 100, 1920, 1080);
        let strut = compute_strut_partial(&right_mon, 3840, 1440, DockPosition::Bottom, 64);
        // Screen bottom is 1440, monitor bottom is 1180 -> 260 + 64 = 324.
        assert_eq!(strut[3], 324);
        assert_eq!(strut[10], 1920);
        assert_eq!(strut[11], 3839);
    }

    #[test]
    fn top_strip_strut_sets_top_edge() {
        let m = mon(0, 0, 2520, 1680);
        assert_eq!(
            compute_top_strip_strut(&m, 30),
            [0, 0, 30, 0, 0, 0, 0, 0, 0, 2519, 0, 0]
        );
    }
}
