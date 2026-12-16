//! GTK4 Settings window bound to [`iskele_core::IskeleConfig`].
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). Targets GTK 4.14 (`v4_14`).

use iskele_core::IskeleConfig;

/// Builds the İskele Settings window bound to an [`gtk4::Application`].
pub fn build_settings_window(
    app: &gtk4::Application,
    _initial_config: IskeleConfig,
) -> gtk4::ApplicationWindow {
    gtk4::ApplicationWindow::builder()
        .application(app)
        .title("İskele Settings")
        .default_width(720)
        .default_height(520)
        .child(
            &gtk4::Label::builder()
                .label("İskele Settings (skeleton)")
                .margin_top(24)
                .margin_bottom(24)
                .build(),
        )
        .build()
}

#[cfg(test)]
mod tests {
    #[test]
    fn crate_compiles_for_gtk4_14() {
        // GTK widget creation requires a display server; UI logic tests belong here.
        let cfg = iskele_core::IskeleConfig::default();
        assert_eq!(cfg.appearance.theme_id, "midnight-glass");
    }
}
