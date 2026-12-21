use iskele_core::config::{load_config, save_config};
use iskele_core::{
    ClockSnapshot, DockPosition, GlassMode, HideMode, IskeleConfig, Rect, WidgetAction, WidgetId,
    WidgetSnapshot,
};
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn config_toml_roundtrip() {
    let mut cfg = IskeleConfig {
        position: DockPosition::Left,
        hide_mode: HideMode::AutoHide,
        ..IskeleConfig::default()
    };
    cfg.geometry.icon_size = 56.0;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("iskele_core_test_{unique}"));
    let path = dir.join("config.toml");

    save_config(&path, &cfg).expect("save config");
    let loaded = load_config(&path).expect("load config");
    assert_eq!(cfg, loaded);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn widget_snapshot_and_action_json_roundtrip() {
    let snap = WidgetSnapshot::Clock(ClockSnapshot {
        formatted_time: "22:15".to_owned(),
        formatted_date: "16 Ara 2026".to_owned(),
        weekday: "Çarşamba".to_owned(),
        epoch_secs: 1_797_448_500,
    });
    let encoded = serde_json::to_string(&snap).expect("serialize snapshot");
    let decoded: WidgetSnapshot = serde_json::from_str(&encoded).expect("deserialize snapshot");
    assert_eq!(snap, decoded);

    let action = WidgetAction::CountdownStartSecs(300);
    let encoded_action = serde_json::to_string(&action).expect("serialize action");
    let decoded_action: WidgetAction =
        serde_json::from_str(&encoded_action).expect("deserialize action");
    assert_eq!(action, decoded_action);

    assert_ne!(WidgetId::Clock, WidgetId::Media);
}

#[test]
fn rect_geometry_helpers() {
    let a = Rect {
        x: 100,
        y: 200,
        width: 50,
        height: 40,
    };
    let b = Rect {
        x: 140,
        y: 220,
        width: 30,
        height: 30,
    };
    let c = Rect {
        x: 150,
        y: 200,
        width: 20,
        height: 20,
    };

    assert!(a.contains_point(100, 200));
    assert!(!a.contains_point(150, 240));
    assert!(a.intersects(b));
    assert!(!a.intersects(c));
}

#[test]
fn glass_mode_serde_and_legacy_aliases() {
    for (mode, expected_toml) in [
        (GlassMode::Glass, "glass_mode = \"glass\""),
        (GlassMode::SemiMatte, "glass_mode = \"semi_matte\""),
        (GlassMode::Matte, "glass_mode = \"matte\""),
    ] {
        let mut cfg = IskeleConfig::default();
        cfg.appearance.glass_mode = mode;
        let encoded = toml::to_string(&cfg).expect("serialize config");
        assert!(
            encoded.contains(expected_toml),
            "missing '{expected_toml}' in:\n{encoded}"
        );
        let decoded: IskeleConfig = toml::from_str(&encoded).expect("deserialize config");
        assert_eq!(decoded.appearance.glass_mode, mode);
    }

    let legacy_blur: IskeleConfig =
        toml::from_str("[appearance]\nglass_mode = \"wallpaper_blur\"\n").expect("legacy blur");
    assert_eq!(legacy_blur.appearance.glass_mode, GlassMode::Glass);
    assert!(!legacy_blur.onboarding_completed);

    let legacy_trans: IskeleConfig =
        toml::from_str("[appearance]\nglass_mode = \"translucent\"\n").expect("legacy translucent");
    assert_eq!(legacy_trans.appearance.glass_mode, GlassMode::SemiMatte);

    let onboarded: IskeleConfig =
        toml::from_str("onboarding_completed = true\n").expect("onboarding flag");
    assert!(onboarded.onboarding_completed);
}

#[test]
fn weather_city_defaults_and_roundtrips() {
    let legacy: IskeleConfig = toml::from_str("hide_for_fullscreen = true\n").expect("legacy");
    assert_eq!(legacy.weather_city, "Istanbul");

    let cfg = IskeleConfig {
        weather_city: "Yalova".to_owned(),
        ..IskeleConfig::default()
    };
    let encoded = toml::to_string(&cfg).expect("serialize");
    assert!(encoded.contains("weather_city = \"Yalova\""));
    let decoded: IskeleConfig = toml::from_str(&encoded).expect("deserialize");
    assert_eq!(decoded.weather_city, "Yalova");
}
