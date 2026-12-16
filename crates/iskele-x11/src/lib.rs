//! X11 / EWMH / XRandR / XComposite / Cinnamon integration layer for İskele.
//!
//! Owned by **Antigravity** (see `WORKSPLIT.md`) for live Cinnamon 6.x verification.

pub mod cinnamon_panel;
pub mod ewmh;
pub mod monitors;
pub mod preview;
pub mod strut;

use iskele_core::Result;

/// Placeholder X11 backend check.
pub fn x11_backend_name() -> &'static str {
    "x11rb"
}

/// Placeholder Cinnamon panel restore hook.
pub fn restore_cinnamon_panel() -> Result<()> {
    cinnamon_panel::restore_panel()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_x11rb_backend() {
        assert_eq!(x11_backend_name(), "x11rb");
    }
}
