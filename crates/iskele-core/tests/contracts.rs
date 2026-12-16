use iskele_core::config::{load_config, save_config};
use iskele_core::{
    ClockSnapshot, DockPosition, HideMode, IskeleConfig, Rect, WidgetAction, WidgetId,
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
