//! GTK 4.14 settings window bound to [`iskele_core::IskeleConfig`].
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). The window edits dock position,
//! size, magnification, appearance, non-AI widgets, the top strip, and Cinnamon
//! integration. Every change is written with [`iskele_core::config::save_config`].
//!
//! GTK API usage stays on the `v4_14` feature. There are no AI widget settings.

/// Invoked with the updated configuration after a settings change.
pub type SettingsCallback = Box<dyn Fn(&iskele_core::IskeleConfig) + 'static>;

mod model;
mod window;

pub use window::{build_settings_window, build_settings_window_at, build_settings_window_with};
