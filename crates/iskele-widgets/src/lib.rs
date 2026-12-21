//! Non-AI widget backends for İskele.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`).
//! **Strict rule:** Do NOT add AI/LLM quota providers to this crate.

pub mod audio_hw;
pub mod clock;
pub mod dbus_sys;
pub mod media;
pub mod screenshot;
pub mod sysinfo;
pub mod weather;

use audio_hw::{
    AudioWidget, BrightnessHelper, BrightnessSource, KeyboardLayoutWidget, SystemAudio,
    SystemBrightness, SystemKeyboard,
};
use clock::{SystemClock as WallSystemClock, register_time_widgets};
use dbus_sys::{QuickSettingsWidget, register_system_widgets};
use iskele_core::{IskeleError, Result, WidgetAction, WidgetId, WidgetProvider, WidgetSnapshot};
use media::MediaWidget;
use screenshot::{ScreenshotWidget, SystemScreenshot};
use std::collections::HashMap;
use sysinfo::register_telemetry_widgets;
use weather::{WeatherQuery, WeatherWidget};

/// Wraps a [`WidgetProvider`] for [`WidgetId::QuickSettings`] with a [`BrightnessHelper`]
/// so `brightness_percent` is populated on poll and `SetBrightnessPercent` actions are handled.
pub struct QuickSettingsWithBrightness<Q, B> {
    inner: Q,
    brightness: BrightnessHelper<B>,
}

impl<Q, B> QuickSettingsWithBrightness<Q, B>
where
    B: BrightnessSource,
{
    pub fn new(inner: Q, brightness_source: B) -> Self {
        Self {
            inner,
            brightness: BrightnessHelper::new(brightness_source),
        }
    }
}

impl<Q, B> WidgetProvider for QuickSettingsWithBrightness<Q, B>
where
    Q: WidgetProvider,
    B: BrightnessSource,
{
    fn id(&self) -> WidgetId {
        WidgetId::QuickSettings
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let mut snapshot = self.inner.poll_snapshot()?;
        if let WidgetSnapshot::QuickSettings(ref mut qs) = snapshot {
            qs.brightness_percent = self.brightness.percent().ok().flatten();
        }
        Ok(snapshot)
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        if self.brightness.apply_action(&action)? {
            return Ok(());
        }
        self.inner.handle_action(action)
    }
}

/// Registry holding active [`WidgetProvider`] instances keyed by [`WidgetId`].
#[derive(Default)]
pub struct WidgetRegistry {
    providers: HashMap<WidgetId, Box<dyn WidgetProvider>>,
}

impl WidgetRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a registry pre-populated with all 17 non-AI system widget providers.
    pub fn with_system_defaults() -> Result<Self> {
        Self::with_weather_city(None)
    }

    /// Builds a registry pre-populated with all 17 non-AI system widget providers,
    /// optionally overriding the Weather widget's city query.
    pub fn with_weather_city(city: Option<&str>) -> Result<Self> {
        let mut registry = Self::new();
        let trimmed = city.map(str::trim).filter(|s| !s.is_empty());
        let weather_query = match trimmed {
            Some(name) if !name.eq_ignore_ascii_case("istanbul") => WeatherQuery::City {
                name: name.to_owned(),
            },
            _ => WeatherQuery::Coordinates {
                latitude: 41.0082,
                longitude: 28.9784,
                label: Some("Istanbul".to_owned()),
            },
        };
        registry.register_all_system_widgets(weather_query)?;
        Ok(registry)
    }

    /// Registers all 17 non-AI system widget providers using the provided `weather_query`.
    pub fn register_all_system_widgets(&mut self, weather_query: WeatherQuery) -> Result<()> {
        register_time_widgets(self, WallSystemClock);
        register_telemetry_widgets(self);
        self.register(Box::new(WeatherWidget::system(weather_query)?));
        self.register(Box::new(MediaWidget::system()));
        register_system_widgets(self);
        // Replace the bus-only QuickSettings provider with one wired to SystemBrightness.
        self.register(Box::new(QuickSettingsWithBrightness::new(
            QuickSettingsWidget::system(),
            SystemBrightness,
        )));
        audio_hw::register_hardware_widgets(
            self,
            AudioWidget::new(SystemAudio),
            KeyboardLayoutWidget::new(SystemKeyboard),
            ScreenshotWidget::new(SystemScreenshot),
        );
        Ok(())
    }

    pub fn register(&mut self, provider: Box<dyn WidgetProvider>) {
        self.providers.insert(provider.id(), provider);
    }

    pub fn poll(&mut self, id: WidgetId) -> Result<WidgetSnapshot> {
        let provider = self
            .providers
            .get_mut(&id)
            .ok_or_else(|| IskeleError::NotFound(format!("widget {id:?} not registered")))?;
        provider.poll_snapshot()
    }

    pub fn dispatch(&mut self, id: WidgetId, action: WidgetAction) -> Result<()> {
        let provider = self
            .providers
            .get_mut(&id)
            .ok_or_else(|| IskeleError::NotFound(format!("widget {id:?} not registered")))?;
        provider.handle_action(action)
    }

    pub fn registered_ids(&self) -> Vec<WidgetId> {
        self.providers.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audio_hw::BacklightNode;
    use iskele_core::QuickSettingsSnapshot;
    use std::sync::{Arc, Mutex};

    struct MockQuickSettings {
        toggled_wifi: bool,
    }

    impl WidgetProvider for MockQuickSettings {
        fn id(&self) -> WidgetId {
            WidgetId::QuickSettings
        }

        fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
            Ok(WidgetSnapshot::QuickSettings(QuickSettingsSnapshot {
                wifi_enabled: !self.toggled_wifi,
                wifi_ssid: Some("IskeleNet".to_owned()),
                bluetooth_enabled: true,
                brightness_percent: None,
                dnd_enabled: false,
            }))
        }

        fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
            if matches!(action, WidgetAction::ToggleWifi) {
                self.toggled_wifi = !self.toggled_wifi;
            }
            Ok(())
        }
    }

    #[derive(Clone)]
    struct MockBrightness {
        current: Arc<Mutex<u64>>,
    }

    impl BrightnessSource for MockBrightness {
        fn backlights(&self) -> Result<Vec<BacklightNode>> {
            let current = *self.current.lock().expect("lock");
            Ok(vec![BacklightNode {
                name: "intel_backlight".to_owned(),
                current,
                max: 100,
            }])
        }

        fn write_backlight(&self, _name: &str, value: u64) -> Result<()> {
            *self.current.lock().expect("lock") = value;
            Ok(())
        }

        fn ddcutil_brightness(&self) -> Result<Option<(u64, u64)>> {
            Ok(None)
        }

        fn set_ddcutil_brightness(&self, _value: u64) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn empty_registry_returns_not_found() {
        let mut reg = WidgetRegistry::new();
        assert_eq!(reg.registered_ids(), []);
        assert!(reg.poll(WidgetId::Clock).is_err());
    }

    #[test]
    fn system_defaults_registers_all_seventeen_non_ai_widgets() {
        let reg = WidgetRegistry::with_system_defaults().expect("register all defaults");
        let ids = reg.registered_ids();
        assert_eq!(ids.len(), 17);
        for expected in [
            WidgetId::Clock,
            WidgetId::Weather,
            WidgetId::DayProgress,
            WidgetId::Stopwatch,
            WidgetId::Countdown,
            WidgetId::Focus,
            WidgetId::SystemStats,
            WidgetId::NetSpeed,
            WidgetId::Battery,
            WidgetId::BluetoothBattery,
            WidgetId::Storage,
            WidgetId::Media,
            WidgetId::Audio,
            WidgetId::QuickSettings,
            WidgetId::KeyboardLayout,
            WidgetId::Screenshot,
            WidgetId::Tray,
        ] {
            assert!(ids.contains(&expected), "missing widget {expected:?}");
        }
    }

    #[test]
    fn quick_settings_brightness_wrapper_reads_and_sets_brightness() {
        let brightness_state = Arc::new(Mutex::new(40));
        let mut widget = QuickSettingsWithBrightness::new(
            MockQuickSettings {
                toggled_wifi: false,
            },
            MockBrightness {
                current: brightness_state,
            },
        );

        let snap = widget.poll_snapshot().expect("poll");
        let WidgetSnapshot::QuickSettings(qs) = snap else {
            panic!("expected QuickSettings snapshot");
        };
        assert_eq!(qs.brightness_percent, Some(40.0));
        assert!(qs.wifi_enabled);

        widget
            .handle_action(WidgetAction::SetBrightnessPercent(75.0))
            .expect("set brightness");
        widget
            .handle_action(WidgetAction::ToggleWifi)
            .expect("toggle wifi");

        let snap_after = widget.poll_snapshot().expect("poll after");
        let WidgetSnapshot::QuickSettings(qs_after) = snap_after else {
            panic!("expected QuickSettings snapshot");
        };
        assert_eq!(qs_after.brightness_percent, Some(75.0));
        assert!(!qs_after.wifi_enabled);
    }
}
