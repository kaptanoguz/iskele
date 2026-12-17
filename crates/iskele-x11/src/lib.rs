//! X11 / EWMH / `XRandR` / `XComposite` / Cinnamon integration layer for İskele.
//!
//! Owned by **Antigravity** (see `WORKSPLIT.md`) for live Cinnamon 6.x verification.

pub mod atoms;
pub mod cinnamon_panel;
pub mod ewmh;
pub mod monitors;
pub mod preview;
pub mod strut;

use atoms::Atoms;
pub use cinnamon_panel::CinnamonPanelGuard;
pub use ewmh::X11WindowTracker;
use iskele_core::{DockPosition, DockShell, MonitorInfo, PreviewImage, Rect, Result, WindowId};
use monitors::map_x11_err;
use std::process::Command;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, ClientMessageData, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as XprotoExt,
    EventMask, Screen, StackMode, Window,
};
use x11rb::rust_connection::RustConnection;

/// Returns the underlying X11 library name.
pub fn x11_backend_name() -> &'static str {
    "x11rb"
}

/// Restores Cinnamon's native panel visibility from backup if present.
pub fn restore_cinnamon_panel() -> Result<()> {
    cinnamon_panel::restore_panel()
}

/// Live X11 implementation of [`DockShell`] and dock window positioning helpers.
pub struct X11Shell {
    conn: RustConnection,
    screen_num: usize,
    root: Window,
    atoms: Atoms,
}

impl X11Shell {
    /// Connects to the active X11 display and interns required atoms.
    pub fn connect() -> Result<Self> {
        let (conn, screen_num) =
            RustConnection::connect(None).map_err(|e| map_x11_err("connect X11", e))?;
        let atoms = Atoms::new(&conn)
            .map_err(|e| map_x11_err("intern atoms cookie", e))?
            .reply()
            .map_err(|e| map_x11_err("intern atoms reply", e))?;
        let root = conn.setup().roots[screen_num].root;
        Ok(Self {
            conn,
            screen_num,
            root,
            atoms,
        })
    }

    fn screen(&self) -> &Screen {
        &self.conn.setup().roots[self.screen_num]
    }

    fn send_root_client_message(
        &self,
        target: Window,
        msg_type: Atom,
        data: [u32; 5],
    ) -> Result<()> {
        let event = ClientMessageEvent {
            response_type: x11rb::protocol::xproto::CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: target,
            type_: msg_type,
            data: ClientMessageData::from(data),
        };
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
                event,
            )
            .map_err(|e| map_x11_err("send_event", e))?;
        self.conn
            .flush()
            .map_err(|e| map_x11_err("flush send_event", e))?;
        Ok(())
    }

    /// Queries connected monitors via `XRandR`.
    pub fn monitors(&self) -> Result<Vec<MonitorInfo>> {
        monitors::query_monitors(&self.conn, self.screen(), &self.atoms)
    }

    /// Marks `dock_window` as `_NET_WM_WINDOW_TYPE_DOCK` + sticky/above/skip-taskbar.
    pub fn configure_dock_window(&self, dock_window: WindowId) -> Result<()> {
        strut::configure_dock_window(&self.conn, &self.atoms, dock_window)
    }

    /// Requests `_NET_WM_STATE_ABOVE` + `_NET_WM_STATE_STICKY` via EWMH client message and raises the dock.
    pub fn raise_dock_window(&self, dock_window: WindowId) -> Result<()> {
        // _NET_WM_STATE_ADD = 1
        let _ = self.send_root_client_message(
            dock_window.0,
            self.atoms._NET_WM_STATE,
            [
                1,
                self.atoms._NET_WM_STATE_ABOVE,
                self.atoms._NET_WM_STATE_STICKY,
                2,
                0,
            ],
        );
        let _ = self.send_root_client_message(
            dock_window.0,
            self.atoms._NET_WM_STATE,
            [
                1,
                self.atoms._NET_WM_STATE_SKIP_TASKBAR,
                self.atoms._NET_WM_STATE_SKIP_PAGER,
                2,
                0,
            ],
        );
        let _ = self.conn.configure_window(
            dock_window.0,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        );
        let _ = self.conn.flush();
        Ok(())
    }

    /// Moves and resizes an X11 window in global root coordinates.
    pub fn move_resize_window(&self, window: WindowId, rect: Rect) -> Result<()> {
        strut::move_resize_window(&self.conn, window, rect)
    }

    /// Sets `_NET_WM_STRUT_PARTIAL` for the optional top status strip.
    pub fn set_top_strip_strut(
        &self,
        strip_window: WindowId,
        monitor: &MonitorInfo,
        height: u32,
    ) -> Result<()> {
        strut::apply_top_strip_strut(&self.conn, &self.atoms, strip_window, monitor, height)
    }

    /// Returns the current global root pointer coordinates `(x, y)`.
    pub fn query_pointer_root(&self) -> Result<(i32, i32)> {
        let reply = self
            .conn
            .query_pointer(self.root)
            .map_err(|e| map_x11_err("query_pointer", e))?
            .reply()
            .map_err(|e| map_x11_err("query_pointer reply", e))?;
        Ok((i32::from(reply.root_x), i32::from(reply.root_y)))
    }

    /// Opens Cinnamon's application launcher / menu via `cinnamon-dbus-command` or `xdotool`.
    pub fn trigger_cinnamon_launcher(&self) {
        let _ = Command::new("xdotool").args(["key", "Super_L"]).spawn();
    }

    /// Opens Cinnamon's Expo window overview via `xdotool`.
    pub fn trigger_cinnamon_expo(&self) {
        let _ = Command::new("xdotool")
            .args(["key", "ctrl+alt+Down"])
            .spawn();
    }
}

impl DockShell for X11Shell {
    fn focus_window(&self, window: WindowId) -> Result<()> {
        let _ = self.conn.map_window(window.0);
        self.send_root_client_message(
            window.0,
            self.atoms._NET_ACTIVE_WINDOW,
            [2, x11rb::CURRENT_TIME, 0, 0, 0],
        )
    }

    fn minimize_window(&self, window: WindowId) -> Result<()> {
        // ICCCM IconicState = 3
        self.send_root_client_message(window.0, self.atoms.WM_CHANGE_STATE, [3, 0, 0, 0, 0])
    }

    fn close_window(&self, window: WindowId) -> Result<()> {
        self.send_root_client_message(
            window.0,
            self.atoms._NET_CLOSE_WINDOW,
            [x11rb::CURRENT_TIME, 2, 0, 0, 0],
        )
    }

    fn toggle_show_desktop(&self) -> Result<()> {
        let current = self
            .conn
            .get_property(
                false,
                self.root,
                self.atoms._NET_SHOWING_DESKTOP,
                x11rb::protocol::xproto::AtomEnum::CARDINAL,
                0,
                1,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32()?.next())
            .unwrap_or(0);
        let next = u32::from(current == 0);
        self.send_root_client_message(
            self.root,
            self.atoms._NET_SHOWING_DESKTOP,
            [next, 0, 0, 0, 0],
        )
    }

    fn capture_preview(
        &self,
        window: WindowId,
        max_width: u32,
        max_height: u32,
    ) -> Result<PreviewImage> {
        preview::capture_window_preview(&self.conn, window, max_width, max_height)
    }

    fn set_dock_strut(
        &self,
        dock_window: WindowId,
        monitor: &MonitorInfo,
        position: DockPosition,
        thickness: u32,
    ) -> Result<()> {
        strut::apply_dock_strut(
            &self.conn,
            &self.atoms,
            self.screen(),
            dock_window,
            monitor,
            position,
            thickness,
        )
    }

    fn set_input_rects(&self, dock_window: WindowId, rects: &[Rect]) -> Result<()> {
        strut::apply_input_rects(&self.conn, dock_window, rects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_x11rb_backend() {
        assert_eq!(x11_backend_name(), "x11rb");
    }
}
