//! EWMH window list, state, active window, and monitor event tracking.

use crate::atoms::Atoms;
use crate::monitors::{find_monitor_for_rect, map_x11_err, query_monitors};
use iskele_core::{
    MonitorInfo, Rect, Result, WindowEvent, WindowId, WindowInfo, WindowState, WindowTracker,
};
use std::collections::HashMap;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as RandrExt};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as XprotoExt, EventMask, Screen,
    Window,
};
use x11rb::rust_connection::RustConnection;

/// Parses a `WM_CLASS` property buffer (`instance\0class\0`) into `(instance, class)`.
pub fn parse_wm_class(bytes: &[u8]) -> (String, String) {
    let mut parts = bytes.split(|&b| b == 0);
    let instance = parts
        .next()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .unwrap_or_default();
    let class = parts
        .next()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .unwrap_or_default();
    (instance, class)
}

/// Subset of interned state atoms used by [`parse_window_state`].
#[derive(Debug, Clone, Copy)]
pub struct StateAtoms {
    pub hidden: Atom,
    pub max_vert: Atom,
    pub max_horz: Atom,
    pub fullscreen: Atom,
    pub urgent: Atom,
    pub skip_taskbar: Atom,
    pub sticky: Atom,
}

/// Maps a slice of `_NET_WM_STATE` atoms into [`WindowState`].
pub fn parse_window_state(atoms_list: &[u32], sa: StateAtoms) -> WindowState {
    let has = |target: Atom| atoms_list.contains(&target);
    WindowState {
        minimized: has(sa.hidden),
        maximized: has(sa.max_vert) || has(sa.max_horz),
        fullscreen: has(sa.fullscreen),
        urgent: has(sa.urgent),
        skip_taskbar: has(sa.skip_taskbar),
        sticky: has(sa.sticky),
    }
}

/// Diffs two window lists into [`WindowEvent::Opened`], [`WindowEvent::Closed`], and [`WindowEvent::Updated`].
pub fn diff_windows(prev: &[WindowInfo], next: &[WindowInfo]) -> Vec<WindowEvent> {
    let mut events = Vec::new();
    let prev_map: HashMap<WindowId, &WindowInfo> = prev.iter().map(|w| (w.id, w)).collect();
    let next_map: HashMap<WindowId, &WindowInfo> = next.iter().map(|w| (w.id, w)).collect();

    for w in prev {
        if !next_map.contains_key(&w.id) {
            events.push(WindowEvent::Closed(w.id));
        }
    }
    for w in next {
        match prev_map.get(&w.id) {
            None => events.push(WindowEvent::Opened(w.clone())),
            Some(old) if *old != w => events.push(WindowEvent::Updated(w.clone())),
            Some(_) => {}
        }
    }
    events
}

/// Returns `true` if a window on `win_desktop` belongs to `current_desktop` (or is sticky/unspecified).
pub fn is_on_current_workspace(win_desktop: Option<u32>, current_desktop: Option<u32>) -> bool {
    match (win_desktop, current_desktop) {
        (None | Some(0xFFFF_FFFF), _) | (_, None) => true,
        (Some(wd), Some(cd)) => wd == cd,
    }
}

/// Live X11/EWMH [`WindowTracker`] backed by `x11rb`.
pub struct X11WindowTracker {
    conn: RustConnection,
    screen_num: usize,
    root: Window,
    atoms: Atoms,
    windows: Vec<WindowInfo>,
    current_workspace_windows: Vec<WindowInfo>,
    monitors: Vec<MonitorInfo>,
    active_window: Option<WindowId>,
    current_desktop: Option<u32>,
    showing_desktop: bool,
}

impl X11WindowTracker {
    /// Connects to the default X11 display and initializes EWMH + `XRandR` tracking.
    pub fn connect() -> Result<Self> {
        let (conn, screen_num) =
            RustConnection::connect(None).map_err(|e| map_x11_err("connect X11", e))?;
        let atoms = Atoms::new(&conn)
            .map_err(|e| map_x11_err("intern atoms cookie", e))?
            .reply()
            .map_err(|e| map_x11_err("intern atoms reply", e))?;
        let root = conn.setup().roots[screen_num].root;

        let attrs = ChangeWindowAttributesAux::new()
            .event_mask(EventMask::PROPERTY_CHANGE | EventMask::SUBSTRUCTURE_NOTIFY);
        conn.change_window_attributes(root, &attrs)
            .map_err(|e| map_x11_err("subscribe root events", e))?;

        let _ = conn.randr_select_input(
            root,
            randr::NotifyMask::SCREEN_CHANGE
                | randr::NotifyMask::CRTC_CHANGE
                | randr::NotifyMask::OUTPUT_CHANGE,
        );
        conn.flush()
            .map_err(|e| map_x11_err("flush tracker connect", e))?;

        let mut tracker = Self {
            conn,
            screen_num,
            root,
            atoms,
            windows: Vec::new(),
            current_workspace_windows: Vec::new(),
            monitors: Vec::new(),
            active_window: None,
            current_desktop: None,
            showing_desktop: false,
        };
        tracker.monitors = query_monitors(&tracker.conn, tracker.screen(), &tracker.atoms)?;
        tracker.active_window = tracker.read_active_window();
        tracker.current_desktop = tracker.read_current_desktop();
        tracker.showing_desktop = tracker.read_showing_desktop();
        let (all, ws) = tracker.read_all_windows();
        tracker.windows = all;
        tracker.current_workspace_windows = ws;
        Ok(tracker)
    }

    /// Returns tracked windows visible on the active EWMH virtual desktop (or sticky).
    pub fn current_workspace_windows(&self) -> Vec<WindowInfo> {
        self.current_workspace_windows.clone()
    }

    fn read_current_desktop(&self) -> Option<u32> {
        self.read_u32_list(
            self.root,
            self.atoms._NET_CURRENT_DESKTOP,
            Atom::from(AtomEnum::CARDINAL),
        )
        .into_iter()
        .next()
    }

    fn screen(&self) -> &Screen {
        &self.conn.setup().roots[self.screen_num]
    }

    fn state_atoms(&self) -> StateAtoms {
        StateAtoms {
            hidden: self.atoms._NET_WM_STATE_HIDDEN,
            max_vert: self.atoms._NET_WM_STATE_MAXIMIZED_VERT,
            max_horz: self.atoms._NET_WM_STATE_MAXIMIZED_HORZ,
            fullscreen: self.atoms._NET_WM_STATE_FULLSCREEN,
            urgent: self.atoms._NET_WM_STATE_DEMANDS_ATTENTION,
            skip_taskbar: self.atoms._NET_WM_STATE_SKIP_TASKBAR,
            sticky: self.atoms._NET_WM_STATE_STICKY,
        }
    }

    fn read_active_window(&self) -> Option<WindowId> {
        let reply = self
            .conn
            .get_property(
                false,
                self.root,
                self.atoms._NET_ACTIVE_WINDOW,
                AtomEnum::WINDOW,
                0,
                1,
            )
            .ok()?
            .reply()
            .ok()?;
        let win = reply.value32()?.next()?;
        if win == 0 { None } else { Some(WindowId(win)) }
    }

    fn read_showing_desktop(&self) -> bool {
        let Some(cookie) = self
            .conn
            .get_property(
                false,
                self.root,
                self.atoms._NET_SHOWING_DESKTOP,
                AtomEnum::CARDINAL,
                0,
                1,
            )
            .ok()
        else {
            return false;
        };
        cookie
            .reply()
            .ok()
            .and_then(|r| r.value32()?.next())
            .is_some_and(|v| v != 0)
    }

    fn read_client_list(&self) -> Vec<Window> {
        let Ok(cookie) = self.conn.get_property(
            false,
            self.root,
            self.atoms._NET_CLIENT_LIST,
            AtomEnum::WINDOW,
            0,
            4096,
        ) else {
            return Vec::new();
        };
        let Ok(reply) = cookie.reply() else {
            return Vec::new();
        };
        reply.value32().map_or_else(Vec::new, Iterator::collect)
    }

    fn read_string_prop(&self, win: Window, prop: Atom, prop_type: Atom) -> Option<String> {
        let reply = self
            .conn
            .get_property(false, win, prop, prop_type, 0, 1024)
            .ok()?
            .reply()
            .ok()?;
        if reply.value.is_empty() {
            return None;
        }
        Some(String::from_utf8_lossy(&reply.value).into_owned())
    }

    fn read_u32_list(&self, win: Window, prop: Atom, prop_type: Atom) -> Vec<u32> {
        let Ok(cookie) = self.conn.get_property(false, win, prop, prop_type, 0, 128) else {
            return Vec::new();
        };
        let Ok(reply) = cookie.reply() else {
            return Vec::new();
        };
        reply.value32().map_or_else(Vec::new, Iterator::collect)
    }

    fn read_window_info(&self, win: Window, active: Option<WindowId>) -> Option<WindowInfo> {
        let types = self.read_u32_list(
            win,
            self.atoms._NET_WM_WINDOW_TYPE,
            Atom::from(AtomEnum::ATOM),
        );
        if types.contains(&self.atoms._NET_WM_WINDOW_TYPE_DOCK)
            || types.contains(&self.atoms._NET_WM_WINDOW_TYPE_DESKTOP)
        {
            return None;
        }

        let states = self.read_u32_list(win, self.atoms._NET_WM_STATE, Atom::from(AtomEnum::ATOM));
        let state = parse_window_state(&states, self.state_atoms());

        let title = self
            .read_string_prop(win, self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING)
            .or_else(|| {
                self.read_string_prop(
                    win,
                    Atom::from(AtomEnum::WM_NAME),
                    Atom::from(AtomEnum::STRING),
                )
            })
            .unwrap_or_default();

        let (wm_instance, wm_class) = self
            .conn
            .get_property(
                false,
                win,
                Atom::from(AtomEnum::WM_CLASS),
                Atom::from(AtomEnum::STRING),
                0,
                256,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .map_or_else(
                || (String::new(), String::new()),
                |r| parse_wm_class(&r.value),
            );

        if wm_class.eq_ignore_ascii_case("iskele") || wm_class.eq_ignore_ascii_case("plank") {
            return None;
        }

        let pid = self
            .read_u32_list(win, self.atoms._NET_WM_PID, Atom::from(AtomEnum::CARDINAL))
            .into_iter()
            .next();

        let desktop_id = self
            .read_string_prop(win, self.atoms._GTK_APPLICATION_ID, self.atoms.UTF8_STRING)
            .map(|id| {
                if id.ends_with(".desktop") {
                    id
                } else {
                    format!("{id}.desktop")
                }
            });

        let geom_reply = self.conn.get_geometry(win).ok()?.reply().ok()?;
        let trans = self
            .conn
            .translate_coordinates(win, self.root, 0, 0)
            .ok()
            .and_then(|c| c.reply().ok());
        let (x, y) = trans.map_or_else(
            || (i32::from(geom_reply.x), i32::from(geom_reply.y)),
            |t| (i32::from(t.dst_x), i32::from(t.dst_y)),
        );
        let geometry = Rect {
            x,
            y,
            width: u32::from(geom_reply.width),
            height: u32::from(geom_reply.height),
        };
        let monitor_name = find_monitor_for_rect(geometry, &self.monitors);
        let id = WindowId(win);

        Some(WindowInfo {
            id,
            title,
            wm_class,
            wm_instance,
            pid,
            desktop_id,
            geometry,
            monitor_name,
            state,
            is_active: active == Some(id),
        })
    }

    fn read_all_windows(&self) -> (Vec<WindowInfo>, Vec<WindowInfo>) {
        let active = self.active_window;
        let cur_desk = self.current_desktop;
        let mut all = Vec::new();
        let mut on_ws = Vec::new();
        for win in self.read_client_list() {
            if let Some(info) = self.read_window_info(win, active) {
                // Subscribe to property & configure changes so move/resize/title updates fire immediately.
                let _ = self.conn.change_window_attributes(
                    win,
                    &ChangeWindowAttributesAux::new()
                        .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
                );
                let win_desk = self
                    .read_u32_list(
                        win,
                        self.atoms._NET_WM_DESKTOP,
                        Atom::from(AtomEnum::CARDINAL),
                    )
                    .into_iter()
                    .next();
                if is_on_current_workspace(win_desk, cur_desk) {
                    on_ws.push(info.clone());
                }
                all.push(info);
            }
        }
        let _ = self.conn.flush();
        (all, on_ws)
    }
}

impl WindowTracker for X11WindowTracker {
    fn windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(self.windows.clone())
    }

    fn monitors(&self) -> Result<Vec<MonitorInfo>> {
        Ok(self.monitors.clone())
    }

    fn poll_events(&mut self) -> Result<Vec<WindowEvent>> {
        let mut need_windows = false;
        let mut need_monitors = false;
        let mut need_active = false;
        let mut need_desktop = false;

        while let Some(ev) = self
            .conn
            .poll_for_event()
            .map_err(|e| map_x11_err("poll_for_event", e))?
        {
            match ev {
                Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => {
                    need_monitors = true;
                    need_windows = true;
                }
                Event::PropertyNotify(prop) => {
                    if prop.window == self.root {
                        if prop.atom == self.atoms._NET_CLIENT_LIST {
                            need_windows = true;
                        } else if prop.atom == self.atoms._NET_ACTIVE_WINDOW {
                            need_active = true;
                            need_windows = true;
                        } else if prop.atom == self.atoms._NET_CURRENT_DESKTOP {
                            self.current_desktop = self.read_current_desktop();
                            need_windows = true;
                        } else if prop.atom == self.atoms._NET_SHOWING_DESKTOP {
                            need_desktop = true;
                        } else if prop.atom == self.atoms._NET_WORKAREA {
                            need_monitors = true;
                        }
                    } else {
                        need_windows = true;
                    }
                }
                Event::ConfigureNotify(_)
                | Event::MapNotify(_)
                | Event::UnmapNotify(_)
                | Event::DestroyNotify(_) => {
                    need_windows = true;
                }
                _ => {}
            }
        }

        let mut events = Vec::new();
        if need_monitors {
            let next_monitors = query_monitors(&self.conn, self.screen(), &self.atoms)?;
            if next_monitors != self.monitors {
                self.monitors.clone_from(&next_monitors);
                events.push(WindowEvent::MonitorsChanged(next_monitors));
            }
        }
        if need_active {
            let next_active = self.read_active_window();
            if next_active != self.active_window {
                self.active_window = next_active;
                events.push(WindowEvent::ActiveChanged(next_active));
            }
        }
        if need_desktop {
            let next_desktop = self.read_showing_desktop();
            if next_desktop != self.showing_desktop {
                self.showing_desktop = next_desktop;
                events.push(WindowEvent::DesktopShowingChanged(next_desktop));
            }
        }
        if need_windows {
            let (next_windows, next_ws) = self.read_all_windows();
            events.extend(diff_windows(&self.windows, &next_windows));
            self.windows = next_windows;
            self.current_workspace_windows = next_ws;
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_window(id: u32, title: &str) -> WindowInfo {
        WindowInfo {
            id: WindowId(id),
            title: title.to_owned(),
            wm_class: "Firefox".to_owned(),
            wm_instance: "Navigator".to_owned(),
            pid: Some(1234),
            desktop_id: Some("firefox.desktop".to_owned()),
            geometry: Rect {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
            },
            monitor_name: Some("eDP-1".to_owned()),
            state: WindowState::default(),
            is_active: false,
        }
    }

    #[test]
    fn parses_wm_class_null_delimited() {
        assert_eq!(
            parse_wm_class(b"Navigator\0firefox\0"),
            ("Navigator".to_owned(), "firefox".to_owned())
        );
        assert_eq!(parse_wm_class(b""), (String::new(), String::new()));
    }

    #[test]
    fn parses_ewmh_window_states() {
        let sa = StateAtoms {
            hidden: 1,
            max_vert: 2,
            max_horz: 3,
            fullscreen: 4,
            urgent: 5,
            skip_taskbar: 6,
            sticky: 7,
        };
        let state = parse_window_state(&[1, 2, 4, 7], sa);
        assert!(state.minimized);
        assert!(state.maximized);
        assert!(state.fullscreen);
        assert!(!state.urgent);
        assert!(!state.skip_taskbar);
        assert!(state.sticky);
    }

    #[test]
    fn diffs_opened_closed_and_updated_windows() {
        let prev = vec![sample_window(1, "Tab A"), sample_window(2, "Old")];
        let next = vec![sample_window(1, "Tab B"), sample_window(3, "New")];
        let events = diff_windows(&prev, &next);
        assert!(events.contains(&WindowEvent::Closed(WindowId(2))));
        assert!(events.contains(&WindowEvent::Opened(sample_window(3, "New"))));
        assert!(events.contains(&WindowEvent::Updated(sample_window(1, "Tab B"))));
    }

    #[test]
    fn checks_workspace_visibility() {
        assert!(is_on_current_workspace(Some(0), Some(0)));
        assert!(!is_on_current_workspace(Some(1), Some(0)));
        assert!(is_on_current_workspace(Some(0xFFFF_FFFF), Some(2)));
        assert!(is_on_current_workspace(None, Some(0)));
    }
}
