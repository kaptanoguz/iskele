//! GTK4 + `gdk4-x11` floating dock UI, wallpaper glass surface, flyouts, and previews.
//!
//! Owned by **Antigravity** (see `WORKSPLIT.md`).

use gtk4::prelude::*;
use iskele_core::{IskeleConfig, Result};
use tracing::info;

/// Application launch mode selected by CLI flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    Dock,
    SettingsOnly,
}

/// Runs the GTK4 application for İskele.
pub fn run_dock_app(config: &IskeleConfig, mode: LaunchMode) -> Result<i32> {
    let app = gtk4::Application::builder()
        .application_id("io.github.kaptanoguz.iskele")
        .build();

    let cfg_clone = config.clone();
    app.connect_activate(move |app| match mode {
        LaunchMode::SettingsOnly => {
            let win = iskele_settings_ui::build_settings_window(app, cfg_clone.clone());
            win.present();
        }
        LaunchMode::Dock => {
            info!(
                position = ?cfg_clone.position,
                x11_backend = iskele_x11::x11_backend_name(),
                "activating iskele dock shell"
            );
            let win = gtk4::ApplicationWindow::builder()
                .application(app)
                .title("İskele")
                .default_width(600)
                .default_height(84)
                .decorated(false)
                .build();
            win.present();
        }
    });

    let exit_code = app.run_with_args::<&str>(&[]);
    Ok(exit_code.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_mode_equality_works() {
        assert_ne!(LaunchMode::Dock, LaunchMode::SettingsOnly);
    }
}
