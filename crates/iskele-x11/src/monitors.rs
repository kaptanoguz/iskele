//! `XRandR` monitor enumeration and work-area calculation.

use crate::atoms::Atoms;
use iskele_core::{IskeleError, MonitorInfo, Rect, Result};
use x11rb::connection::Connection;
use x11rb::protocol::randr::{self, ConnectionExt as RandrExt};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as XprotoExt, Screen, Window};

/// Queries connected active monitors via `XRandR` and computes their work areas.
pub fn query_monitors<C: Connection>(
    conn: &C,
    screen: &Screen,
    atoms: &Atoms,
) -> Result<Vec<MonitorInfo>> {
    let root = screen.root;
    let work_area = read_workarea(conn, root, atoms).unwrap_or(Rect {
        x: 0,
        y: 0,
        width: u32::from(screen.width_in_pixels),
        height: u32::from(screen.height_in_pixels),
    });

    let primary_output = conn
        .randr_get_output_primary(root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.output);

    let mut monitors = Vec::new();
    if let Ok(res_cookie) = conn.randr_get_screen_resources_current(root)
        && let Ok(res) = res_cookie.reply()
    {
        let timestamp = res.config_timestamp;
        for &output in &res.outputs {
            let Ok(out_cookie) = conn.randr_get_output_info(output, timestamp) else {
                continue;
            };
            let Ok(out_info) = out_cookie.reply() else {
                continue;
            };
            if out_info.connection != randr::Connection::CONNECTED || out_info.crtc == 0 {
                continue;
            }
            let Ok(crtc_cookie) = conn.randr_get_crtc_info(out_info.crtc, timestamp) else {
                continue;
            };
            let Ok(crtc) = crtc_cookie.reply() else {
                continue;
            };
            if crtc.width == 0 || crtc.height == 0 {
                continue;
            }
            let geom = Rect {
                x: i32::from(crtc.x),
                y: i32::from(crtc.y),
                width: u32::from(crtc.width),
                height: u32::from(crtc.height),
            };
            let name = String::from_utf8_lossy(&out_info.name).into_owned();
            let wa = intersect_rect(geom, work_area).unwrap_or(geom);
            monitors.push(MonitorInfo {
                name,
                geometry: geom,
                work_area: wa,
                scale_factor: 1.0,
                is_primary: primary_output == Some(output),
            });
        }
    }

    if monitors.is_empty() {
        let geom = Rect {
            x: 0,
            y: 0,
            width: u32::from(screen.width_in_pixels),
            height: u32::from(screen.height_in_pixels),
        };
        monitors.push(MonitorInfo {
            name: "default".to_owned(),
            geometry: geom,
            work_area: intersect_rect(geom, work_area).unwrap_or(geom),
            scale_factor: 1.0,
            is_primary: true,
        });
    } else if !monitors.iter().any(|m| m.is_primary)
        && let Some(first) = monitors.first_mut()
    {
        first.is_primary = true;
    }

    Ok(monitors)
}

fn read_workarea<C: Connection>(conn: &C, root: Window, atoms: &Atoms) -> Option<Rect> {
    let reply = conn
        .get_property(false, root, atoms._NET_WORKAREA, AtomEnum::CARDINAL, 0, 4)
        .ok()?
        .reply()
        .ok()?;
    let vals: Vec<u32> = reply.value32()?.collect();
    if vals.len() < 4 {
        return None;
    }
    Some(Rect {
        x: i32::try_from(vals[0]).unwrap_or(0),
        y: i32::try_from(vals[1]).unwrap_or(0),
        width: vals[2],
        height: vals[3],
    })
}

/// Computes the intersection of two rectangles, or `None` if disjoint.
pub fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    let x2 = a.right().min(b.right());
    let y2 = a.bottom().min(b.bottom());
    if x2 <= x1 || y2 <= y1 {
        return None;
    }
    Some(Rect {
        x: x1,
        y: y1,
        width: u32::try_from(x2 - x1).ok()?,
        height: u32::try_from(y2 - y1).ok()?,
    })
}

/// Finds the monitor name that has the largest overlap area with `rect`.
pub fn find_monitor_for_rect(rect: Rect, monitors: &[MonitorInfo]) -> Option<String> {
    let mut best: Option<(u64, &str)> = None;
    let cx = rect.x.saturating_add_unsigned(rect.width / 2);
    let cy = rect.y.saturating_add_unsigned(rect.height / 2);

    for monitor in monitors {
        if let Some(overlap) = intersect_rect(rect, monitor.geometry) {
            let area = u64::from(overlap.width) * u64::from(overlap.height);
            if best.is_none_or(|(best_area, _)| area > best_area) {
                best = Some((area, monitor.name.as_str()));
            }
        } else if monitor.geometry.contains_point(cx, cy) && best.is_none() {
            best = Some((0, monitor.name.as_str()));
        }
    }

    best.map(|(_, name)| name.to_owned())
}

pub(crate) fn map_x11_err(ctx: &str, err: impl std::fmt::Display) -> IskeleError {
    IskeleError::Platform(format!("{ctx}: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(name: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorInfo {
        let geometry = Rect {
            x,
            y,
            width: w,
            height: h,
        };
        MonitorInfo {
            name: name.to_owned(),
            geometry,
            work_area: geometry,
            scale_factor: 1.0,
            is_primary: primary,
        }
    }

    #[test]
    fn intersect_rect_computes_overlap_and_disjoint() {
        let a = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let b = Rect {
            x: 100,
            y: 30,
            width: 1920,
            height: 1020,
        };
        assert_eq!(
            intersect_rect(a, b),
            Some(Rect {
                x: 100,
                y: 30,
                width: 1820,
                height: 1020
            })
        );

        let c = Rect {
            x: 2000,
            y: 0,
            width: 500,
            height: 500,
        };
        assert_eq!(intersect_rect(a, c), None);
    }

    #[test]
    fn find_monitor_for_rect_picks_largest_overlap() {
        let monitors = vec![
            mon("eDP-1", 0, 0, 1920, 1080, true),
            mon("HDMI-1", 1920, 0, 2560, 1440, false),
        ];

        let mostly_right = Rect {
            x: 1800,
            y: 100,
            width: 800,
            height: 600,
        };
        assert_eq!(
            find_monitor_for_rect(mostly_right, &monitors).as_deref(),
            Some("HDMI-1")
        );

        let on_left = Rect {
            x: 50,
            y: 50,
            width: 400,
            height: 300,
        };
        assert_eq!(
            find_monitor_for_rect(on_left, &monitors).as_deref(),
            Some("eDP-1")
        );
    }
}
