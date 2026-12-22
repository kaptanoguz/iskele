//! GTK4 + `gdk4-x11` floating dock UI, wallpaper glass surface, flyouts, and previews.
//!
//! Owned by **Antigravity** (see `WORKSPLIT.md`).

pub mod dock;
pub mod flyouts;
pub mod hover_model;
pub mod hover_panel;
pub mod launcher;
pub mod onboarding;
pub mod theme_runtime;
pub mod top_strip;
pub mod wallpaper;
pub mod widget_worker;
pub mod widgets_bar;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use iskele_core::config::{default_config_path, save_config};
use iskele_core::{IskeleConfig, Result};
use std::time::Duration;
use tracing::info;

/// Application launch mode selected by CLI flags or first-launch state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    Dock,
    SettingsOnly,
    SetupWizard,
}

/// Runs the GTK4 application for İskele.
pub fn run_dock_app(
    config: &IskeleConfig,
    mode: LaunchMode,
    smoke_test_ms: Option<u64>,
) -> Result<i32> {
    let flags = if smoke_test_ms.is_some() || mode != LaunchMode::Dock {
        gio::ApplicationFlags::NON_UNIQUE
    } else {
        gio::ApplicationFlags::FLAGS_NONE
    };
    let app = gtk4::Application::builder()
        .application_id("io.github.kaptanoguz.iskele")
        .flags(flags)
        .build();

    let cfg_clone = config.clone();
    app.connect_activate(move |app| {
        gtk4::Window::set_default_icon_name("io.github.kaptanoguz.iskele");
        if let Some(existing) = app.windows().first() {
            existing.present();
            return;
        }
        match mode {
            LaunchMode::SettingsOnly => {
                let _theme = theme_runtime::ThemeRuntime::install(&cfg_clone.appearance);
                let win = iskele_settings_ui::build_settings_window(app, cfg_clone.clone());
                win.present();
            }
            LaunchMode::SetupWizard => {
                let _theme = theme_runtime::ThemeRuntime::install(&cfg_clone.appearance);
                let app_launch = app.clone();
                let is_smoke = smoke_test_ms.is_some();
                let win = onboarding::build_onboarding_window(
                    app,
                    cfg_clone.clone(),
                    Box::new(move |final_cfg: IskeleConfig| {
                        let _ = save_config(&default_config_path(), &final_cfg);
                        if !is_smoke {
                            dock::activate_dock_shell(&app_launch, &final_cfg);
                        }
                    }),
                );
                win.present();
            }
            LaunchMode::Dock => {
                info!(
                    position = ?cfg_clone.position,
                    x11_backend = iskele_x11::x11_backend_name(),
                    "activating iskele dock shell"
                );
                dock::activate_dock_shell(app, &cfg_clone);
            }
        }

        if let Some(ms) = smoke_test_ms {
            let app_quit = app.clone();
            glib::timeout_add_local_once(Duration::from_millis(ms), move || {
                info!(ms, "smoke test timer elapsed; exiting cleanly");
                app_quit.quit();
            });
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
        assert_ne!(LaunchMode::Dock, LaunchMode::SetupWizard);
    }
}
