//! UPower, BlueZ, NetworkManager, and StatusNotifierItem backends.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). These providers talk to the
//! system and session buses through `zbus` and degrade to an empty snapshot
//! when a service is missing. Unit tests drive them with in-memory sources and
//! D-Bus variant fixtures, so they never open a socket.
//!
//! Do Not Disturb prefers Cinnamon's
//! `org.cinnamon.desktop.notifications` / `display-notifications` key, which is
//! the switch the panel edits. That key is the inverse of Do Not Disturb and
//! lives in dconf, so the live widget reads and writes it with `gsettings`.
//! When the key cannot be read, the widget uses the session-bus
//! `org.freedesktop.Notifications` `Inhibited` property instead.
//!
//! Brightness is not part of this backend. Quick settings leave it empty.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::Duration;

use iskele_core::{
    BatterySnapshot, BatteryStatus, BluetoothBatterySnapshot, BluetoothDeviceBattery, IskeleError,
    QuickSettingsSnapshot, Result, TrayItem, TraySnapshot, WidgetAction, WidgetId, WidgetProvider,
    WidgetSnapshot,
};
use zbus::proxy::CacheProperties;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Structure};

const METHOD_TIMEOUT: Duration = Duration::from_millis(750);
const DBUS_PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DBUS_OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

const UPOWER_SERVICE: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const UPOWER_IFACE: &str = "org.freedesktop.UPower";
const UPOWER_DEVICE: &str = "org.freedesktop.UPower.Device";

const BLUEZ_SERVICE: &str = "org.bluez";
const BLUEZ_ADAPTER: &str = "org.bluez.Adapter1";
const BLUEZ_DEVICE: &str = "org.bluez.Device1";
const BLUEZ_BATTERY: &str = "org.bluez.Battery1";

const NM_SERVICE: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_IFACE: &str = "org.freedesktop.NetworkManager";
const NM_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
/// `NM_DEVICE_TYPE_WIFI` in NetworkManager.
const NM_DEVICE_TYPE_WIFI: u32 = 2;

const NOTIFY_SERVICE: &str = "org.freedesktop.Notifications";
const NOTIFY_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFY_IFACE: &str = "org.freedesktop.Notifications";
const CINNAMON_NOTIFICATIONS_SCHEMA: &str = "org.cinnamon.desktop.notifications";
const CINNAMON_DISPLAY_NOTIFICATIONS: &str = "display-notifications";

const WATCHER_SERVICE: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
const SNI_IFACE: &str = "org.kde.StatusNotifierItem";
const SNI_PATH: &str = "/StatusNotifierItem";

type BusResult<T> = std::result::Result<T, BusError>;
type PropertyMap = HashMap<String, OwnedVariant>;
type InterfaceMap = HashMap<String, PropertyMap>;
type ManagedObjects = HashMap<OwnedObjectPath, InterfaceMap>;

#[derive(Debug)]
enum BusError {
    Unavailable,
    Failed(String),
}

impl std::fmt::Display for BusError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => formatter.write_str("D-Bus service is unavailable"),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

fn widget_error(err: &BusError) -> IskeleError {
    IskeleError::Widget(err.to_string())
}

fn unsupported(widget: &str, action: &WidgetAction) -> IskeleError {
    IskeleError::Widget(format!("{widget} widget does not handle {action:?}"))
}

/// UPower `org.freedesktop.UPower.Device` properties the battery widget reads.
#[derive(Debug, Clone, PartialEq)]
struct UPowerDevice {
    present: bool,
    /// UPower `State`: 0 unknown, 1 charging, 2 discharging, 3 empty,
    /// 4 fully charged, 5 pending charge, 6 pending discharge.
    state: u32,
    percentage: f64,
    time_to_empty_secs: i64,
    time_to_full_secs: i64,
}

/// One BlueZ adapter (`org.bluez.Adapter1`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct BlueZAdapter {
    powered: bool,
}

/// One BlueZ device (`org.bluez.Device1`) plus an optional `Battery1` percentage.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BlueZDevice {
    path: String,
    address: String,
    name: String,
    alias: String,
    icon: String,
    connected: bool,
    paired: bool,
    percentage: Option<u8>,
}

/// Wi-Fi, Bluetooth, and Do Not Disturb inputs before snapshot conversion.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct QuickSettingsReading {
    wifi_enabled: bool,
    wifi_ssid: Option<String>,
    bluetooth_enabled: bool,
    /// Cinnamon `display-notifications`, when the schema key can be read.
    display_notifications: Option<bool>,
    /// `org.freedesktop.Notifications.Inhibited`, when that property exists.
    notifications_inhibited: Option<bool>,
}

/// Value a Do Not Disturb toggle should write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DndUpdate {
    /// New `display-notifications` value. Do Not Disturb is the inverse.
    DisplayNotifications(bool),
    /// New `Inhibited` value. This one matches Do Not Disturb directly.
    Inhibited(bool),
}

/// A StatusNotifierItem the watcher listed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StatusItem {
    service: String,
    id: String,
    title: String,
    status: String,
    icon_name: String,
    attention_icon_name: String,
    tooltip: Option<String>,
    menu_path: String,
    item_is_menu: bool,
}

/// Bus name and object path parsed from a watcher registration string.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SniAddress {
    service: String,
    path: String,
}

/// Map a UPower `State` integer onto [`BatteryStatus`].
///
/// Empty (3) has no dedicated variant, so it stays on the discharge side.
/// Pending charge (5) and pending discharge (6) are idle, so they are
/// [`BatteryStatus::NotCharging`].
fn battery_status_from_upower(state: u32) -> BatteryStatus {
    match state {
        1 => BatteryStatus::Charging,
        2 | 3 => BatteryStatus::Discharging,
        4 => BatteryStatus::Full,
        5 | 6 => BatteryStatus::NotCharging,
        _ => BatteryStatus::Unknown,
    }
}

fn finite_percent(raw: f64) -> f32 {
    if raw.is_finite() {
        raw.clamp(0.0, 100.0) as f32
    } else {
        0.0
    }
}

fn positive_secs(raw: i64) -> Option<u64> {
    u64::try_from(raw).ok().filter(|secs| *secs > 0)
}

fn battery_snapshot_from_upower(device: &UPowerDevice) -> BatterySnapshot {
    BatterySnapshot {
        present: device.present,
        percentage: finite_percent(device.percentage),
        status: battery_status_from_upower(device.state),
        time_to_empty_secs: positive_secs(device.time_to_empty_secs),
        time_to_full_secs: positive_secs(device.time_to_full_secs),
    }
}

fn battery_unavailable() -> BatterySnapshot {
    BatterySnapshot {
        present: false,
        percentage: 0.0,
        status: BatteryStatus::Unknown,
        time_to_empty_secs: None,
        time_to_full_secs: None,
    }
}

fn upower_from_properties(props: &PropertyMap) -> Option<UPowerDevice> {
    let known = [
        "IsPresent",
        "State",
        "Percentage",
        "TimeToEmpty",
        "TimeToFull",
    ];
    if known.iter().all(|key| !props.contains_key(*key)) {
        return None;
    }
    Some(UPowerDevice {
        present: props
            .get("IsPresent")
            .and_then(variant_bool)
            .unwrap_or(false),
        state: props.get("State").and_then(variant_u32).unwrap_or(0),
        percentage: props.get("Percentage").and_then(variant_f64).unwrap_or(0.0),
        time_to_empty_secs: props.get("TimeToEmpty").and_then(variant_i64).unwrap_or(0),
        time_to_full_secs: props.get("TimeToFull").and_then(variant_i64).unwrap_or(0),
    })
}

fn device_visible(device: &BlueZDevice) -> bool {
    device.paired || device.connected || device.percentage.is_some()
}

fn device_label(device: &BlueZDevice) -> String {
    first_nonempty(&device.alias)
        .or_else(|| first_nonempty(&device.name))
        .or_else(|| first_nonempty(&device.address))
        .unwrap_or_else(|| device.path.clone())
}

fn bluetooth_device(device: &BlueZDevice) -> BluetoothDeviceBattery {
    BluetoothDeviceBattery {
        address: device.address.clone(),
        name: device_label(device),
        icon: first_nonempty(&device.icon),
        percentage: device.percentage.map(|value| value.min(100)),
        connected: device.connected,
    }
}

fn bluetooth_snapshot(
    adapters: &[BlueZAdapter],
    devices: &[BlueZDevice],
) -> BluetoothBatterySnapshot {
    let mut listed: Vec<&BlueZDevice> = devices
        .iter()
        .filter(|device| device_visible(device))
        .collect();
    listed.sort_by(|left, right| {
        left.address
            .cmp(&right.address)
            .then(left.path.cmp(&right.path))
    });
    BluetoothBatterySnapshot {
        adapter_powered: adapters.iter().any(|adapter| adapter.powered),
        devices: listed.into_iter().map(bluetooth_device).collect(),
    }
}

fn bluetooth_unavailable() -> BluetoothBatterySnapshot {
    BluetoothBatterySnapshot {
        adapter_powered: false,
        devices: Vec::new(),
    }
}

fn bluez_parts(objects: &ManagedObjects) -> (Vec<BlueZAdapter>, Vec<BlueZDevice>) {
    let mut paths: Vec<&OwnedObjectPath> = objects.keys().collect();
    paths.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    let mut adapters = Vec::new();
    let mut devices = Vec::new();
    for path in paths {
        let Some(interfaces) = objects.get(path) else {
            continue;
        };
        if let Some(adapter) = interfaces.get(BLUEZ_ADAPTER) {
            adapters.push(BlueZAdapter {
                powered: adapter
                    .get("Powered")
                    .and_then(variant_bool)
                    .unwrap_or(false),
            });
        }
        if let Some(device) = interfaces.get(BLUEZ_DEVICE) {
            let percentage = interfaces.get(BLUEZ_BATTERY).and_then(|battery| {
                battery
                    .get("Percentage")
                    .and_then(variant_u8)
                    .map(|value| value.min(100))
            });
            devices.push(BlueZDevice {
                path: path.as_str().to_owned(),
                address: device
                    .get("Address")
                    .and_then(variant_text)
                    .unwrap_or_default(),
                name: device
                    .get("Name")
                    .and_then(variant_text)
                    .unwrap_or_default(),
                alias: device
                    .get("Alias")
                    .and_then(variant_text)
                    .unwrap_or_default(),
                icon: device
                    .get("Icon")
                    .and_then(variant_text)
                    .unwrap_or_default(),
                connected: device
                    .get("Connected")
                    .and_then(variant_bool)
                    .unwrap_or(false),
                paired: device.get("Paired").and_then(variant_bool).unwrap_or(false),
                percentage,
            });
        }
    }
    (adapters, devices)
}

/// Decode a NetworkManager access-point `Ssid` (`ay`).
///
/// Trailing NUL bytes are padding. A non-UTF-8 SSID is kept with replacement
/// characters. A blank or whitespace-only value is treated as no network.
fn ssid_from_bytes(bytes: &[u8]) -> Option<String> {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |index| index + 1);
    let bytes = &bytes[..end];
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    if text.trim().is_empty() {
        None
    } else {
        Some(text.into_owned())
    }
}

/// Do Not Disturb from the Cinnamon key and, failing that, `Inhibited`.
///
/// Cinnamon wins when `display_notifications` is `Some`, because that is the
/// key the desktop toggle writes. The schema default is notifications on, so
/// a missing key and a missing `Inhibited` property both mean Do Not Disturb
/// is off.
fn dnd_enabled(display_notifications: Option<bool>, inhibited: Option<bool>) -> bool {
    if let Some(display) = display_notifications {
        return !display;
    }
    inhibited.unwrap_or(false)
}

/// Choose the write that flips Do Not Disturb, preferring the Cinnamon key.
fn dnd_toggle(display_notifications: Option<bool>, inhibited: Option<bool>) -> Option<DndUpdate> {
    if let Some(display) = display_notifications {
        return Some(DndUpdate::DisplayNotifications(!display));
    }
    inhibited.map(|value| DndUpdate::Inhibited(!value))
}

fn parse_gsettings_bool(text: &str) -> Option<bool> {
    match text.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn quick_settings_snapshot(reading: &QuickSettingsReading) -> QuickSettingsSnapshot {
    QuickSettingsSnapshot {
        wifi_enabled: reading.wifi_enabled,
        wifi_ssid: if reading.wifi_enabled {
            reading.wifi_ssid.clone()
        } else {
            None
        },
        bluetooth_enabled: reading.bluetooth_enabled,
        brightness_percent: None,
        dnd_enabled: dnd_enabled(
            reading.display_notifications,
            reading.notifications_inhibited,
        ),
    }
}

fn quick_unavailable() -> QuickSettingsSnapshot {
    QuickSettingsSnapshot {
        wifi_enabled: false,
        wifi_ssid: None,
        bluetooth_enabled: false,
        brightness_percent: None,
        dnd_enabled: false,
    }
}

/// Split a StatusNotifierWatcher registration into a bus name and object path.
///
/// `org.kde.StatusNotifierItem-1-1` uses `/StatusNotifierItem`.
/// `name/org/ayatana/NotificationItem/app` uses that object path.
/// A bare object path has no bus name and cannot be activated.
fn parse_sni_registration(raw: &str) -> Option<SniAddress> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('/') {
        return None;
    }
    let (service, rest) = raw.split_once('/').unwrap_or((raw, ""));
    if service.is_empty() {
        return None;
    }
    let path = if rest.is_empty() {
        SNI_PATH.to_owned()
    } else {
        format!("/{rest}")
    };
    let path = if path == "/" {
        SNI_PATH.to_owned()
    } else {
        path
    };
    Some(SniAddress {
        service: service.to_owned(),
        path,
    })
}

fn tray_item_from_status(item: &StatusItem) -> TrayItem {
    let title = first_nonempty(&item.title)
        .or_else(|| first_nonempty(&item.id))
        .unwrap_or_else(|| item.service.clone());
    let icon_name = if item.status == "NeedsAttention" {
        first_nonempty(&item.attention_icon_name).or_else(|| first_nonempty(&item.icon_name))
    } else {
        first_nonempty(&item.icon_name)
    };
    let menu = item.menu_path.trim();
    let has_menu = item.item_is_menu || (!menu.is_empty() && menu != "/");
    TrayItem {
        service: item.service.clone(),
        title,
        icon_name,
        tooltip: item.tooltip.clone().filter(|text| !text.trim().is_empty()),
        has_menu,
    }
}

fn tray_unavailable() -> TraySnapshot {
    TraySnapshot { items: Vec::new() }
}

fn first_nonempty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn variant_bool(value: &OwnedVariant) -> Option<bool> {
    bool::try_from(value).ok()
}

fn variant_u8(value: &OwnedVariant) -> Option<u8> {
    u8::try_from(value).ok()
}

fn variant_u32(value: &OwnedVariant) -> Option<u32> {
    if let Ok(number) = u32::try_from(value) {
        return Some(number);
    }
    if let Ok(number) = u64::try_from(value) {
        return u32::try_from(number).ok();
    }
    if let Ok(number) = i64::try_from(value) {
        return u32::try_from(number).ok();
    }
    i32::try_from(value)
        .ok()
        .and_then(|number| u32::try_from(number).ok())
}

fn variant_i64(value: &OwnedVariant) -> Option<i64> {
    if let Ok(number) = i64::try_from(value) {
        return Some(number);
    }
    if let Ok(number) = u64::try_from(value) {
        return i64::try_from(number).ok();
    }
    if let Ok(number) = i32::try_from(value) {
        return Some(i64::from(number));
    }
    u32::try_from(value).ok().map(i64::from)
}

fn variant_f64(value: &OwnedVariant) -> Option<f64> {
    if let Ok(number) = f64::try_from(value) {
        return Some(number);
    }
    variant_i64(value).map(|number| number as f64)
}

fn variant_text(value: &OwnedVariant) -> Option<String> {
    <&str>::try_from(value).ok().and_then(first_nonempty)
}

fn variant_field_text(value: &zbus::Variant<'_>) -> Option<String> {
    value.downcast_ref::<&str>().ok().and_then(first_nonempty)
}

fn variant_path(value: &OwnedVariant) -> Option<String> {
    <&zbus::ObjectPath<'_>>::try_from(value)
        .ok()
        .map(|path| path.as_str().to_owned())
}

/// Tooltip text from a string or the StatusNotifierItem `(sa(iiay)ss)` struct.
///
/// The description (field 4) wins. The title (field 3) fills an empty description.
fn tooltip_text(value: &OwnedVariant) -> Option<String> {
    if let Some(text) = variant_text(value) {
        return Some(text);
    }
    let Ok(structure) = <&Structure<'_>>::try_from(value) else {
        return None;
    };
    let fields = structure.fields();
    fields
        .get(3)
        .and_then(variant_field_text)
        .or_else(|| fields.get(2).and_then(variant_field_text))
}

fn status_from_properties(address: &SniAddress, props: &PropertyMap) -> TrayItem {
    let item = StatusItem {
        service: address.service.clone(),
        id: props.get("Id").and_then(variant_text).unwrap_or_default(),
        title: props
            .get("Title")
            .and_then(variant_text)
            .unwrap_or_default(),
        status: props
            .get("Status")
            .and_then(variant_text)
            .unwrap_or_default(),
        icon_name: props
            .get("IconName")
            .and_then(variant_text)
            .unwrap_or_default(),
        attention_icon_name: props
            .get("AttentionIconName")
            .and_then(variant_text)
            .unwrap_or_default(),
        tooltip: props.get("ToolTip").and_then(tooltip_text),
        menu_path: props.get("Menu").and_then(variant_path).unwrap_or_default(),
        item_is_menu: props
            .get("ItemIsMenu")
            .and_then(variant_bool)
            .unwrap_or(false),
    };
    tray_item_from_status(&item)
}

fn read_gsettings_bool(schema: &str, key: &str) -> Option<bool> {
    let output = Command::new("gsettings")
        .args(["get", schema, key])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_gsettings_bool(&String::from_utf8_lossy(&output.stdout))
}

fn gsettings_failure(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = stderr.trim();
    if text.is_empty() {
        format!("gsettings exited with {}", output.status)
    } else {
        text.chars().take(200).collect()
    }
}

fn write_gsettings_bool(schema: &str, key: &str, value: bool) -> Result<()> {
    let literal = if value { "true" } else { "false" };
    let output = Command::new("gsettings")
        .args(["set", schema, key, literal])
        .stdin(Stdio::null())
        .output()
        .map_err(|err| IskeleError::Widget(format!("gsettings failed to start: {err}")))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(IskeleError::Widget(gsettings_failure(&output)))
    }
}

fn system_bus() -> zbus::Result<Connection> {
    // `tokio` stays disabled, so `block_on` uses zbus's built-in runtime.
    zbus::block_on(
        zbus::connection::Builder::system()
            .method_timeout(METHOD_TIMEOUT)
            .build(),
    )
}

fn session_bus() -> zbus::Result<Connection> {
    zbus::block_on(
        zbus::connection::Builder::session()
            .method_timeout(METHOD_TIMEOUT)
            .build(),
    )
}

async fn proxy_for<'a>(
    connection: &Connection,
    destination: &'a str,
    path: &'a str,
    interface: &'a str,
) -> zbus::Result<zbus::Proxy<'a>> {
    zbus::proxy::Builder::<zbus::Proxy<'_>>::new(connection)
        .destination(destination)
        .path(path)
        .interface(interface)
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

async fn all_properties(
    connection: &Connection,
    service: &str,
    path: &str,
    interface: &str,
) -> zbus::Result<PropertyMap> {
    let proxy = proxy_for(connection, service, path, DBUS_PROPERTIES).await?;
    proxy.call("GetAll", &(interface,)).await
}

async fn set_bool(
    connection: &Connection,
    service: &str,
    path: &str,
    interface: &str,
    name: &str,
    value: bool,
) -> zbus::Result<()> {
    let proxy = proxy_for(connection, service, path, interface).await?;
    proxy
        .set_property(name, value)
        .await
        .map_err(|err| zbus::Error::Failure(err.to_string()))?;
    Ok(())
}

async fn read_upower(connection: &Connection) -> zbus::Result<Option<UPowerDevice>> {
    let root = proxy_for(connection, UPOWER_SERVICE, UPOWER_PATH, UPOWER_IFACE).await?;
    let display: OwnedObjectPath = root.call("GetDisplayDevice", &()).await?;
    let path = display.as_str();
    if path == "/" {
        return Ok(None);
    }
    let path = path.to_owned();
    let props = all_properties(connection, UPOWER_SERVICE, &path, UPOWER_DEVICE).await?;
    Ok(upower_from_properties(&props))
}

async fn managed_objects(connection: &Connection, service: &str) -> zbus::Result<ManagedObjects> {
    let proxy = proxy_for(connection, service, "/", DBUS_OBJECT_MANAGER).await?;
    proxy.call("GetManagedObjects", &()).await
}

async fn read_bluetooth(connection: &Connection) -> zbus::Result<BluetoothBatterySnapshot> {
    let objects = managed_objects(connection, BLUEZ_SERVICE).await?;
    let (adapters, devices) = bluez_parts(&objects);
    Ok(bluetooth_snapshot(&adapters, &devices))
}

fn adapter_targets(objects: &ManagedObjects) -> Vec<(String, bool)> {
    let mut paths: Vec<&OwnedObjectPath> = objects.keys().collect();
    paths.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    let mut adapters = Vec::new();
    for path in paths {
        let Some(adapter) = objects
            .get(path)
            .and_then(|ifaces| ifaces.get(BLUEZ_ADAPTER))
        else {
            continue;
        };
        adapters.push((
            path.as_str().to_owned(),
            adapter
                .get("Powered")
                .and_then(variant_bool)
                .unwrap_or(false),
        ));
    }
    adapters
}

async fn toggle_bluetooth(connection: &Connection) -> zbus::Result<()> {
    let objects = managed_objects(connection, BLUEZ_SERVICE).await?;
    let adapters = adapter_targets(&objects);
    if adapters.is_empty() {
        return Err(zbus::Error::Failure("no bluetooth adapter".to_owned()));
    }
    let powered = adapters.iter().any(|(_, adapter_powered)| *adapter_powered);
    for (path, _) in &adapters {
        set_bool(
            connection,
            BLUEZ_SERVICE,
            path,
            BLUEZ_ADAPTER,
            "Powered",
            !powered,
        )
        .await?;
    }
    Ok(())
}

async fn wifi_ssid(connection: &Connection, device_path: &str) -> Option<String> {
    let device = proxy_for(connection, NM_SERVICE, device_path, NM_DEVICE)
        .await
        .ok()?;
    let kind: u32 = device.get_property("DeviceType").await.ok()?;
    if kind != NM_DEVICE_TYPE_WIFI {
        return None;
    }
    let wireless = proxy_for(connection, NM_SERVICE, device_path, NM_WIRELESS)
        .await
        .ok()?;
    let access_point: OwnedObjectPath = wireless.get_property("ActiveAccessPoint").await.ok()?;
    if access_point.as_str() == "/" {
        return None;
    }
    let access = proxy_for(
        connection,
        NM_SERVICE,
        access_point.as_str(),
        NM_ACCESS_POINT,
    )
    .await
    .ok()?;
    let bytes: Vec<u8> = access.get_property("Ssid").await.ok()?;
    ssid_from_bytes(&bytes)
}

async fn read_wifi(connection: &Connection) -> zbus::Result<(bool, Option<String>)> {
    let manager = proxy_for(connection, NM_SERVICE, NM_PATH, NM_IFACE).await?;
    let enabled: bool = manager.get_property("WirelessEnabled").await?;
    if !enabled {
        return Ok((false, None));
    }
    let devices: Vec<OwnedObjectPath> = manager.call("GetDevices", &()).await?;
    let mut paths: Vec<String> = devices
        .iter()
        .map(|path| path.as_str().to_owned())
        .collect();
    paths.sort();
    let mut ssid = None;
    for path in &paths {
        if let Some(found) = wifi_ssid(connection, path).await {
            ssid = Some(found);
            break;
        }
    }
    Ok((true, ssid))
}

async fn toggle_wifi(connection: &Connection) -> zbus::Result<()> {
    let manager = proxy_for(connection, NM_SERVICE, NM_PATH, NM_IFACE).await?;
    let enabled: bool = manager.get_property("WirelessEnabled").await?;
    set_bool(
        connection,
        NM_SERVICE,
        NM_PATH,
        NM_IFACE,
        "WirelessEnabled",
        !enabled,
    )
    .await
}

async fn read_inhibited(connection: &Connection) -> Option<bool> {
    let proxy = proxy_for(connection, NOTIFY_SERVICE, NOTIFY_PATH, NOTIFY_IFACE)
        .await
        .ok()?;
    proxy.get_property("Inhibited").await.ok()
}

async fn set_inhibited(connection: &Connection, value: bool) -> zbus::Result<()> {
    set_bool(
        connection,
        NOTIFY_SERVICE,
        NOTIFY_PATH,
        NOTIFY_IFACE,
        "Inhibited",
        value,
    )
    .await
}

struct ListedTrayItem {
    item: TrayItem,
    path: String,
}

async fn read_tray(connection: &Connection) -> zbus::Result<Vec<ListedTrayItem>> {
    let watcher = proxy_for(connection, WATCHER_SERVICE, WATCHER_PATH, WATCHER_IFACE).await?;
    let names: Vec<String> = watcher
        .get_property("RegisteredStatusNotifierItems")
        .await?;
    let mut listed = Vec::new();
    for name in names {
        let Some(address) = parse_sni_registration(&name) else {
            continue;
        };
        let Ok(props) =
            all_properties(connection, &address.service, &address.path, SNI_IFACE).await
        else {
            continue;
        };
        listed.push(ListedTrayItem {
            item: status_from_properties(&address, &props),
            path: address.path,
        });
    }
    sort_listed(&mut listed);
    Ok(listed)
}

fn sort_listed(listed: &mut [ListedTrayItem]) {
    listed.sort_by(|left, right| {
        left.item
            .service
            .cmp(&right.item.service)
            .then(left.item.title.cmp(&right.item.title))
    });
}

async fn activate_item(
    connection: &Connection,
    service: &str,
    path: &str,
    x: i32,
    y: i32,
) -> zbus::Result<()> {
    let proxy = proxy_for(connection, service, path, SNI_IFACE).await?;
    proxy.call::<_, _, ()>("Activate", &(x, y)).await
}

trait BatterySource: Send + Sync {
    fn read(&mut self) -> BusResult<UPowerDevice>;
}

struct IdleBattery;

impl BatterySource for IdleBattery {
    fn read(&mut self) -> BusResult<UPowerDevice> {
        Err(BusError::Unavailable)
    }
}

struct LiveBattery {
    connection: Connection,
}

impl LiveBattery {
    fn connect() -> zbus::Result<Self> {
        Ok(Self {
            connection: system_bus()?,
        })
    }
}

impl BatterySource for LiveBattery {
    fn read(&mut self) -> BusResult<UPowerDevice> {
        zbus::block_on(read_upower(&self.connection))
            .ok()
            .flatten()
            .ok_or(BusError::Unavailable)
    }
}

/// UPower display-device battery.
///
/// [`Self::system`] uses the system bus. A missing bus or a missing
/// `org.freedesktop.UPower` service yields a not-present snapshot.
#[must_use]
pub struct BatteryWidget {
    source: Box<dyn BatterySource>,
}

impl BatteryWidget {
    /// System-bus battery, or an empty battery when UPower cannot be reached.
    pub fn system() -> Self {
        let source: Box<dyn BatterySource> = match LiveBattery::connect() {
            Ok(source) => Box::new(source),
            Err(_) => Box::new(IdleBattery),
        };
        Self { source }
    }
}

impl WidgetProvider for BatteryWidget {
    fn id(&self) -> WidgetId {
        WidgetId::Battery
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let snapshot = match self.source.read() {
            Ok(device) => battery_snapshot_from_upower(&device),
            Err(_) => battery_unavailable(),
        };
        Ok(WidgetSnapshot::Battery(snapshot))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        Err(unsupported("battery", &action))
    }
}

trait BluetoothSource: Send + Sync {
    fn read(&mut self) -> BusResult<BluetoothBatterySnapshot>;
}

struct IdleBluetooth;

impl BluetoothSource for IdleBluetooth {
    fn read(&mut self) -> BusResult<BluetoothBatterySnapshot> {
        Err(BusError::Unavailable)
    }
}

struct LiveBluetooth {
    connection: Connection,
}

impl LiveBluetooth {
    fn connect() -> zbus::Result<Self> {
        Ok(Self {
            connection: system_bus()?,
        })
    }
}

impl BluetoothSource for LiveBluetooth {
    fn read(&mut self) -> BusResult<BluetoothBatterySnapshot> {
        zbus::block_on(read_bluetooth(&self.connection)).map_err(|_| BusError::Unavailable)
    }
}

/// BlueZ adapter power and per-device battery.
///
/// [`Self::system`] uses the system bus. Paired devices, connected devices,
/// and devices that expose `Battery1` are listed. Discovery results without a
/// battery are left out.
#[must_use]
pub struct BluetoothBatteryWidget {
    source: Box<dyn BluetoothSource>,
}

impl BluetoothBatteryWidget {
    /// System-bus BlueZ widget, or an unpowered empty list when BlueZ is absent.
    pub fn system() -> Self {
        let source: Box<dyn BluetoothSource> = match LiveBluetooth::connect() {
            Ok(source) => Box::new(source),
            Err(_) => Box::new(IdleBluetooth),
        };
        Self { source }
    }
}

impl WidgetProvider for BluetoothBatteryWidget {
    fn id(&self) -> WidgetId {
        WidgetId::BluetoothBattery
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let snapshot = self
            .source
            .read()
            .unwrap_or_else(|_| bluetooth_unavailable());
        Ok(WidgetSnapshot::BluetoothBattery(snapshot))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        Err(unsupported("bluetooth battery", &action))
    }
}

trait QuickSource: Send + Sync {
    fn read(&mut self) -> BusResult<QuickSettingsReading>;
    fn toggle_wifi(&mut self) -> Result<()>;
    fn toggle_bluetooth(&mut self) -> Result<()>;
    fn toggle_dnd(&mut self) -> Result<()>;
}

struct LiveQuickSettings {
    system: Option<Connection>,
    session: Option<Connection>,
}

impl LiveQuickSettings {
    fn connect() -> Self {
        Self {
            system: system_bus().ok(),
            session: session_bus().ok(),
        }
    }

    fn inhibited(&self) -> Option<bool> {
        self.session
            .as_ref()
            .and_then(|connection| zbus::block_on(read_inhibited(connection)))
    }
}

impl QuickSource for LiveQuickSettings {
    fn read(&mut self) -> BusResult<QuickSettingsReading> {
        let (wifi_enabled, wifi_ssid) = self
            .system
            .as_ref()
            .and_then(|connection| zbus::block_on(read_wifi(connection)).ok())
            .unwrap_or((false, None));
        let bluetooth_enabled = self
            .system
            .as_ref()
            .and_then(|connection| zbus::block_on(read_bluetooth(connection)).ok())
            .is_some_and(|snapshot| snapshot.adapter_powered);
        let display_notifications = read_gsettings_bool(
            CINNAMON_NOTIFICATIONS_SCHEMA,
            CINNAMON_DISPLAY_NOTIFICATIONS,
        );
        let notifications_inhibited = if display_notifications.is_some() {
            None
        } else {
            self.inhibited()
        };
        Ok(QuickSettingsReading {
            wifi_enabled,
            wifi_ssid,
            bluetooth_enabled,
            display_notifications,
            notifications_inhibited,
        })
    }

    fn toggle_wifi(&mut self) -> Result<()> {
        let Some(connection) = self.system.as_ref() else {
            return Err(IskeleError::Widget(
                "NetworkManager is unavailable".to_owned(),
            ));
        };
        zbus::block_on(toggle_wifi(connection)).map_err(|err| IskeleError::Widget(err.to_string()))
    }

    fn toggle_bluetooth(&mut self) -> Result<()> {
        let Some(connection) = self.system.as_ref() else {
            return Err(IskeleError::Widget("BlueZ is unavailable".to_owned()));
        };
        zbus::block_on(toggle_bluetooth(connection))
            .map_err(|err| IskeleError::Widget(err.to_string()))
    }

    fn toggle_dnd(&mut self) -> Result<()> {
        let display = read_gsettings_bool(
            CINNAMON_NOTIFICATIONS_SCHEMA,
            CINNAMON_DISPLAY_NOTIFICATIONS,
        );
        let inhibited = if display.is_some() {
            None
        } else {
            self.inhibited()
        };
        match dnd_toggle(display, inhibited) {
            Some(DndUpdate::DisplayNotifications(value)) => write_gsettings_bool(
                CINNAMON_NOTIFICATIONS_SCHEMA,
                CINNAMON_DISPLAY_NOTIFICATIONS,
                value,
            ),
            Some(DndUpdate::Inhibited(value)) => {
                let Some(connection) = self.session.as_ref() else {
                    return Err(IskeleError::Widget(
                        "Do Not Disturb control is unavailable".to_owned(),
                    ));
                };
                zbus::block_on(set_inhibited(connection, value))
                    .map_err(|err| IskeleError::Widget(err.to_string()))
            }
            None => Err(IskeleError::Widget(
                "Do Not Disturb control is unavailable".to_owned(),
            )),
        }
    }
}

/// Wi-Fi, Bluetooth, and Do Not Disturb quick settings.
///
/// [`Self::system`] reads NetworkManager and BlueZ on the system bus.
/// Each missing service leaves its own fields off; the others still update.
/// Brightness stays empty.
#[must_use]
pub struct QuickSettingsWidget {
    source: Box<dyn QuickSource>,
}

impl QuickSettingsWidget {
    /// Bus-backed quick settings. Missing buses leave Wi-Fi and Bluetooth off.
    pub fn system() -> Self {
        Self {
            source: Box::new(LiveQuickSettings::connect()),
        }
    }
}

impl WidgetProvider for QuickSettingsWidget {
    fn id(&self) -> WidgetId {
        WidgetId::QuickSettings
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let snapshot = match self.source.read() {
            Ok(reading) => quick_settings_snapshot(&reading),
            Err(_) => quick_unavailable(),
        };
        Ok(WidgetSnapshot::QuickSettings(snapshot))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        match action {
            WidgetAction::ToggleWifi => self.source.toggle_wifi(),
            WidgetAction::ToggleBluetooth => self.source.toggle_bluetooth(),
            WidgetAction::ToggleDnd => self.source.toggle_dnd(),
            other => Err(unsupported("quick settings", &other)),
        }
    }
}

trait TraySource: Send + Sync {
    fn read(&mut self) -> BusResult<Vec<TrayItem>>;
    fn activate(&mut self, service: &str, x: i32, y: i32) -> BusResult<()>;
}

struct IdleTray;

impl TraySource for IdleTray {
    fn read(&mut self) -> BusResult<Vec<TrayItem>> {
        Err(BusError::Unavailable)
    }

    fn activate(&mut self, _service: &str, _x: i32, _y: i32) -> BusResult<()> {
        Err(BusError::Unavailable)
    }
}

struct LiveTray {
    connection: Connection,
    paths: HashMap<String, String>,
}

impl LiveTray {
    fn connect() -> zbus::Result<Self> {
        Ok(Self {
            connection: session_bus()?,
            paths: HashMap::new(),
        })
    }
}

impl TraySource for LiveTray {
    fn read(&mut self) -> BusResult<Vec<TrayItem>> {
        let listed =
            zbus::block_on(read_tray(&self.connection)).map_err(|_| BusError::Unavailable)?;
        self.paths.clear();
        for entry in &listed {
            self.paths
                .entry(entry.item.service.clone())
                .or_insert_with(|| entry.path.clone());
        }
        Ok(listed.into_iter().map(|entry| entry.item).collect())
    }

    fn activate(&mut self, service: &str, x: i32, y: i32) -> BusResult<()> {
        let path = self
            .paths
            .get(service)
            .cloned()
            .unwrap_or_else(|| SNI_PATH.to_owned());
        zbus::block_on(activate_item(&self.connection, service, &path, x, y))
            .map_err(|err| BusError::Failed(err.to_string()))
    }
}

/// StatusNotifierItem tray.
///
/// [`Self::system`] follows `org.kde.StatusNotifierWatcher` on the session bus.
/// [`WidgetAction::TrayActivate`] calls `Activate` on that item.
#[must_use]
pub struct TrayWidget {
    source: Box<dyn TraySource>,
}

impl TrayWidget {
    /// Session-bus tray, or an empty tray when the watcher cannot be reached.
    pub fn system() -> Self {
        let source: Box<dyn TraySource> = match LiveTray::connect() {
            Ok(source) => Box::new(source),
            Err(_) => Box::new(IdleTray),
        };
        Self { source }
    }
}

impl WidgetProvider for TrayWidget {
    fn id(&self) -> WidgetId {
        WidgetId::Tray
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let snapshot = match self.source.read() {
            Ok(items) => TraySnapshot { items },
            Err(_) => tray_unavailable(),
        };
        Ok(WidgetSnapshot::Tray(snapshot))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        match action {
            WidgetAction::TrayActivate { service, x, y } => {
                if service.is_empty() {
                    return Err(IskeleError::Widget(
                        "tray activation needs a service name".to_owned(),
                    ));
                }
                self.source
                    .activate(&service, x, y)
                    .map_err(|err| widget_error(&err))
            }
            other => Err(unsupported("tray", &other)),
        }
    }
}

/// Register the four D-Bus system widgets.
///
/// Each backend connects on its own and substitutes an empty snapshot when its
/// bus or service is absent.
pub fn register_system_widgets(registry: &mut crate::WidgetRegistry) {
    registry.register(Box::new(BatteryWidget::system()));
    registry.register(Box::new(BluetoothBatteryWidget::system()));
    registry.register(Box::new(QuickSettingsWidget::system()));
    registry.register(Box::new(TrayWidget::system()));
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::{
        BatterySource, BatteryWidget, BlueZAdapter, BlueZDevice, BluetoothBatteryWidget,
        BluetoothSource, BusError, BusResult, DndUpdate, InterfaceMap, ListedTrayItem,
        ManagedObjects, PropertyMap, QuickSettingsReading, QuickSettingsWidget, QuickSource,
        SniAddress, StatusItem, TraySource, TrayWidget, UPowerDevice, battery_snapshot_from_upower,
        battery_status_from_upower, battery_unavailable, bluetooth_snapshot, bluetooth_unavailable,
        bluez_parts, dnd_enabled, dnd_toggle, parse_gsettings_bool, parse_sni_registration,
        quick_settings_snapshot, quick_unavailable, sort_listed, ssid_from_bytes,
        status_from_properties, tooltip_text, tray_item_from_status, upower_from_properties,
    };
    use iskele_core::{BatteryStatus, WidgetAction, WidgetId, WidgetProvider, WidgetSnapshot};
    use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant, Str, Structure};

    fn owned(value: impl Into<OwnedVariant>) -> OwnedVariant {
        value.into()
    }

    fn owned_text(text: &str) -> OwnedVariant {
        OwnedVariant::from(Str::from(text))
    }

    fn owned_path(path: &str) -> OwnedVariant {
        let object = ObjectPath::try_from(path).expect("object path");
        OwnedVariant::from(object)
    }

    fn owned_structure(structure: Structure<'_>) -> OwnedVariant {
        OwnedVariant::try_from(structure).expect("structure")
    }

    fn properties(entries: Vec<(&str, OwnedVariant)>) -> PropertyMap {
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect()
    }

    fn object_path(path: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(path).expect("object path")
    }

    struct FixedBattery(UPowerDevice);

    impl BatterySource for FixedBattery {
        fn read(&mut self) -> BusResult<UPowerDevice> {
            Ok(self.0.clone())
        }
    }

    struct FailingBattery;

    impl BatterySource for FailingBattery {
        fn read(&mut self) -> BusResult<UPowerDevice> {
            Err(BusError::Unavailable)
        }
    }

    struct FailingBluetooth;

    impl BluetoothSource for FailingBluetooth {
        fn read(&mut self) -> BusResult<super::BluetoothBatterySnapshot> {
            Err(BusError::Unavailable)
        }
    }

    #[derive(Default)]
    struct MemoryQuick {
        reading: QuickSettingsReading,
        fail_read: bool,
    }

    impl QuickSource for MemoryQuick {
        fn read(&mut self) -> BusResult<QuickSettingsReading> {
            if self.fail_read {
                Err(BusError::Unavailable)
            } else {
                Ok(self.reading.clone())
            }
        }

        fn toggle_wifi(&mut self) -> iskele_core::Result<()> {
            self.reading.wifi_enabled = !self.reading.wifi_enabled;
            Ok(())
        }

        fn toggle_bluetooth(&mut self) -> iskele_core::Result<()> {
            self.reading.bluetooth_enabled = !self.reading.bluetooth_enabled;
            Ok(())
        }

        fn toggle_dnd(&mut self) -> iskele_core::Result<()> {
            match dnd_toggle(
                self.reading.display_notifications,
                self.reading.notifications_inhibited,
            ) {
                Some(DndUpdate::DisplayNotifications(value)) => {
                    self.reading.display_notifications = Some(value);
                    Ok(())
                }
                Some(DndUpdate::Inhibited(value)) => {
                    self.reading.notifications_inhibited = Some(value);
                    Ok(())
                }
                None => Err(iskele_core::IskeleError::Widget(
                    "Do Not Disturb control is unavailable".to_owned(),
                )),
            }
        }
    }

    struct MemoryTray {
        items: Vec<iskele_core::TrayItem>,
        fail_read: bool,
        activations: Arc<Mutex<Vec<(String, i32, i32)>>>,
    }

    impl TraySource for MemoryTray {
        fn read(&mut self) -> BusResult<Vec<iskele_core::TrayItem>> {
            if self.fail_read {
                Err(BusError::Unavailable)
            } else {
                Ok(self.items.clone())
            }
        }

        fn activate(&mut self, service: &str, x: i32, y: i32) -> BusResult<()> {
            if self.fail_read {
                return Err(BusError::Unavailable);
            }
            self.activations
                .lock()
                .expect("activations")
                .push((service.to_owned(), x, y));
            Ok(())
        }
    }

    fn charging_device() -> UPowerDevice {
        UPowerDevice {
            present: true,
            state: 1,
            percentage: 40.0,
            time_to_empty_secs: 0,
            time_to_full_secs: 3_600,
        }
    }

    #[test]
    fn upower_states_cover_the_battery_enum() {
        let cases = [
            (0, BatteryStatus::Unknown),
            (1, BatteryStatus::Charging),
            (2, BatteryStatus::Discharging),
            (3, BatteryStatus::Discharging),
            (4, BatteryStatus::Full),
            (5, BatteryStatus::NotCharging),
            (6, BatteryStatus::NotCharging),
            (99, BatteryStatus::Unknown),
        ];
        for (state, expected) in cases {
            assert_eq!(battery_status_from_upower(state), expected);
        }
    }

    #[test]
    fn upower_snapshot_maps_charge_time_and_clamps_percentage() {
        let snapshot = battery_snapshot_from_upower(&charging_device());
        assert!(snapshot.present);
        assert_eq!(snapshot.percentage, 40.0);
        assert_eq!(snapshot.status, BatteryStatus::Charging);
        assert_eq!(snapshot.time_to_empty_secs, None);
        assert_eq!(snapshot.time_to_full_secs, Some(3_600));

        let mut over = charging_device();
        over.percentage = 140.5;
        over.time_to_empty_secs = -5;
        over.time_to_full_secs = 0;
        let snapshot = battery_snapshot_from_upower(&over);
        assert_eq!(snapshot.percentage, 100.0);
        assert_eq!(snapshot.time_to_empty_secs, None);
        assert_eq!(snapshot.time_to_full_secs, None);

        let mut missing = charging_device();
        missing.percentage = f64::NAN;
        assert_eq!(battery_snapshot_from_upower(&missing).percentage, 0.0);
        missing.percentage = f64::NEG_INFINITY;
        assert_eq!(battery_snapshot_from_upower(&missing).percentage, 0.0);
    }

    #[test]
    fn upower_property_map_decodes_the_display_device() {
        let props = properties(vec![
            ("IsPresent", owned(true)),
            ("State", owned(2_u32)),
            ("Percentage", owned(55.0_f64)),
            ("TimeToEmpty", owned(1_800_i64)),
            ("TimeToFull", owned(0_i64)),
        ]);
        let device = upower_from_properties(&props).expect("device");
        let snapshot = battery_snapshot_from_upower(&device);
        assert!(snapshot.present);
        assert_eq!(snapshot.status, BatteryStatus::Discharging);
        assert_eq!(snapshot.percentage, 55.0);
        assert_eq!(snapshot.time_to_empty_secs, Some(1_800));
        assert_eq!(snapshot.time_to_full_secs, None);
        assert!(upower_from_properties(&PropertyMap::new()).is_none());
    }

    #[test]
    fn bluetooth_snapshot_sorts_labels_and_skips_discovery() {
        let adapters = vec![
            BlueZAdapter { powered: false },
            BlueZAdapter { powered: true },
        ];
        let devices = vec![
            BlueZDevice {
                path: "/org/bluez/hci0/dev_BB".to_owned(),
                address: "BB:BB".to_owned(),
                name: "Keyboard".to_owned(),
                alias: "  Desk keyboard  ".to_owned(),
                icon: "input-keyboard".to_owned(),
                connected: true,
                paired: true,
                percentage: Some(120),
            },
            BlueZDevice {
                path: "/org/bluez/hci0/dev_AA".to_owned(),
                address: "AA:AA".to_owned(),
                name: "Mouse".to_owned(),
                alias: String::new(),
                icon: "   ".to_owned(),
                connected: false,
                paired: false,
                percentage: Some(10),
            },
            BlueZDevice {
                path: "/org/bluez/hci0/dev_CC".to_owned(),
                address: "CC:CC".to_owned(),
                name: "Phone".to_owned(),
                alias: String::new(),
                icon: String::new(),
                connected: false,
                paired: false,
                percentage: None,
            },
        ];
        let snapshot = bluetooth_snapshot(&adapters, &devices);
        assert!(snapshot.adapter_powered);
        assert_eq!(snapshot.devices.len(), 2);
        assert_eq!(snapshot.devices[0].address, "AA:AA");
        assert_eq!(snapshot.devices[0].name, "Mouse");
        assert_eq!(snapshot.devices[0].icon, None);
        assert_eq!(snapshot.devices[0].percentage, Some(10));
        assert!(!snapshot.devices[0].connected);
        assert_eq!(snapshot.devices[1].name, "Desk keyboard");
        assert_eq!(snapshot.devices[1].icon.as_deref(), Some("input-keyboard"));
        assert_eq!(snapshot.devices[1].percentage, Some(100));
        assert!(!bluetooth_snapshot(&[], &[]).adapter_powered);
        let off = bluetooth_snapshot(&[BlueZAdapter { powered: false }], &[]);
        assert!(!off.adapter_powered);
        assert_eq!(off.devices, []);
    }

    #[test]
    fn bluez_managed_objects_join_adapter_device_and_battery() {
        let mut hci0 = InterfaceMap::new();
        hci0.insert(
            super::BLUEZ_ADAPTER.to_owned(),
            properties(vec![("Powered", owned(true))]),
        );
        let mut mouse = InterfaceMap::new();
        mouse.insert(
            super::BLUEZ_DEVICE.to_owned(),
            properties(vec![
                ("Address", owned_text("AA:BB:CC:DD:EE:FF")),
                ("Alias", owned_text("Travel mouse")),
                ("Icon", owned_text("input-mouse")),
                ("Connected", owned(true)),
                ("Paired", owned(true)),
            ]),
        );
        mouse.insert(
            super::BLUEZ_BATTERY.to_owned(),
            properties(vec![("Percentage", owned(80_u8))]),
        );
        let mut objects = ManagedObjects::new();
        objects.insert(object_path("/org/bluez/hci0"), hci0);
        objects.insert(object_path("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF"), mouse);
        let (adapters, devices) = bluez_parts(&objects);
        let snapshot = bluetooth_snapshot(&adapters, &devices);
        assert!(snapshot.adapter_powered);
        assert_eq!(snapshot.devices.len(), 1);
        assert_eq!(snapshot.devices[0].address, "AA:BB:CC:DD:EE:FF");
        assert_eq!(snapshot.devices[0].name, "Travel mouse");
        assert_eq!(snapshot.devices[0].percentage, Some(80));
        assert!(snapshot.devices[0].connected);
    }

    #[test]
    fn ssid_bytes_drop_padding_and_blank_values() {
        assert_eq!(ssid_from_bytes(b"cafe\0\0").as_deref(), Some("cafe"));
        assert_eq!(ssid_from_bytes(b"  a").as_deref(), Some("  a"));
        assert_eq!(ssid_from_bytes(b"caf\xc3\xa9").as_deref(), Some("café"));
        assert_eq!(ssid_from_bytes(&[0xff, b'a']).as_deref(), Some("\u{fffd}a"));
        assert_eq!(ssid_from_bytes(b"\0\0"), None);
        assert_eq!(ssid_from_bytes(b"   "), None);
        assert_eq!(ssid_from_bytes(b""), None);
    }

    #[test]
    fn dnd_prefers_the_cinnamon_key_and_toggles_that_source() {
        assert!(!dnd_enabled(Some(true), Some(true)));
        assert!(dnd_enabled(Some(false), Some(false)));
        assert!(dnd_enabled(None, Some(true)));
        assert!(!dnd_enabled(None, Some(false)));
        assert!(!dnd_enabled(None, None));

        assert_eq!(
            dnd_toggle(Some(true), Some(false)),
            Some(DndUpdate::DisplayNotifications(false))
        );
        assert_eq!(
            dnd_toggle(Some(false), None),
            Some(DndUpdate::DisplayNotifications(true))
        );
        assert_eq!(
            dnd_toggle(None, Some(false)),
            Some(DndUpdate::Inhibited(true))
        );
        assert_eq!(
            dnd_toggle(None, Some(true)),
            Some(DndUpdate::Inhibited(false))
        );
        assert_eq!(dnd_toggle(None, None), None);
    }

    #[test]
    fn gsettings_bool_parser_accepts_only_true_and_false() {
        assert_eq!(parse_gsettings_bool("true\n"), Some(true));
        assert_eq!(parse_gsettings_bool("  false  "), Some(false));
        assert_eq!(parse_gsettings_bool(""), None);
        assert_eq!(parse_gsettings_bool("yes"), None);
        assert_eq!(parse_gsettings_bool("True"), None);
    }

    #[test]
    fn quick_settings_hide_ssid_when_wifi_is_off_and_omit_brightness() {
        let reading = QuickSettingsReading {
            wifi_enabled: false,
            wifi_ssid: Some("cafe".to_owned()),
            bluetooth_enabled: true,
            display_notifications: Some(false),
            notifications_inhibited: Some(false),
        };
        let snapshot = quick_settings_snapshot(&reading);
        assert!(!snapshot.wifi_enabled);
        assert_eq!(snapshot.wifi_ssid, None);
        assert!(snapshot.bluetooth_enabled);
        assert_eq!(snapshot.brightness_percent, None);
        assert!(snapshot.dnd_enabled);

        let mut on = reading;
        on.wifi_enabled = true;
        on.display_notifications = Some(true);
        let snapshot = quick_settings_snapshot(&on);
        assert_eq!(snapshot.wifi_ssid.as_deref(), Some("cafe"));
        assert!(!snapshot.dnd_enabled);
    }

    #[test]
    fn sni_registration_splits_bus_name_and_path() {
        assert_eq!(
            parse_sni_registration(" org.kde.StatusNotifierItem-1-1 "),
            Some(SniAddress {
                service: "org.kde.StatusNotifierItem-1-1".to_owned(),
                path: "/StatusNotifierItem".to_owned(),
            })
        );
        assert_eq!(
            parse_sni_registration("org.kde.StatusNotifierItem-1-1/StatusNotifierItem"),
            Some(SniAddress {
                service: "org.kde.StatusNotifierItem-1-1".to_owned(),
                path: "/StatusNotifierItem".to_owned(),
            })
        );
        assert_eq!(
            parse_sni_registration(":1.42/org/ayatana/NotificationItem/nm"),
            Some(SniAddress {
                service: ":1.42".to_owned(),
                path: "/org/ayatana/NotificationItem/nm".to_owned(),
            })
        );
        assert_eq!(parse_sni_registration("/StatusNotifierItem"), None);
        assert_eq!(parse_sni_registration("   "), None);
        assert_eq!(parse_sni_registration(""), None);
    }

    #[test]
    fn tray_item_uses_attention_icon_menu_and_title_fallback() {
        let item = tray_item_from_status(&StatusItem {
            service: "org.example.Item".to_owned(),
            id: "nm".to_owned(),
            title: String::new(),
            status: "NeedsAttention".to_owned(),
            icon_name: "network-wireless".to_owned(),
            attention_icon_name: "network-wireless-acquiring".to_owned(),
            tooltip: Some("  ".to_owned()),
            menu_path: "/".to_owned(),
            item_is_menu: false,
        });
        assert_eq!(item.title, "nm");
        assert_eq!(
            item.icon_name.as_deref(),
            Some("network-wireless-acquiring")
        );
        assert_eq!(item.tooltip, None);
        assert!(!item.has_menu);

        let menu = tray_item_from_status(&StatusItem {
            service: "org.example.Item".to_owned(),
            id: String::new(),
            title: "Network".to_owned(),
            status: "Active".to_owned(),
            icon_name: "network-wireless".to_owned(),
            attention_icon_name: "network-wireless-acquiring".to_owned(),
            tooltip: Some("Connected".to_owned()),
            menu_path: "/Menu".to_owned(),
            item_is_menu: false,
        });
        assert_eq!(menu.title, "Network");
        assert_eq!(menu.icon_name.as_deref(), Some("network-wireless"));
        assert_eq!(menu.tooltip.as_deref(), Some("Connected"));
        assert!(menu.has_menu);

        let named_only = tray_item_from_status(&StatusItem {
            service: "org.example.Only".to_owned(),
            id: String::new(),
            title: String::new(),
            status: "Passive".to_owned(),
            icon_name: String::new(),
            attention_icon_name: String::new(),
            tooltip: None,
            menu_path: "/".to_owned(),
            item_is_menu: true,
        });
        assert_eq!(named_only.title, "org.example.Only");
        assert!(named_only.has_menu);
    }

    #[test]
    fn tooltip_reads_a_string_or_the_sni_structure() {
        assert_eq!(
            tooltip_text(&owned_text("  Connected  ")).as_deref(),
            Some("Connected")
        );
        let structure = Structure::builder()
            .add_field("network-wireless")
            .add_field("pixmaps-ignored")
            .add_field("Network")
            .add_field("Connected to cafe")
            .build()
            .expect("tooltip structure");
        assert_eq!(
            tooltip_text(&owned_structure(structure)).as_deref(),
            Some("Connected to cafe")
        );
        let title_only = Structure::builder()
            .add_field("icon")
            .add_field("unused")
            .add_field("Network")
            .add_field("")
            .build()
            .expect("title tooltip");
        assert_eq!(
            tooltip_text(&owned_structure(title_only)).as_deref(),
            Some("Network")
        );
        assert_eq!(tooltip_text(&owned(4_u32)), None);
    }

    #[test]
    fn tray_properties_decode_menu_path_and_tooltip() {
        let address = SniAddress {
            service: "org.example.Item".to_owned(),
            path: "/StatusNotifierItem".to_owned(),
        };
        let structure = Structure::builder()
            .add_field("icon")
            .add_field("unused")
            .add_field("Title")
            .add_field("Ready")
            .build()
            .expect("tooltip");
        let props = properties(vec![
            ("Id", owned_text("example")),
            ("Title", owned_text("Example")),
            ("Status", owned_text("Active")),
            ("IconName", owned_text("example-icon")),
            ("ToolTip", owned_structure(structure)),
            ("Menu", owned_path("/Menu")),
            ("ItemIsMenu", owned(false)),
        ]);
        let item = status_from_properties(&address, &props);
        assert_eq!(item.service, "org.example.Item");
        assert_eq!(item.title, "Example");
        assert_eq!(item.icon_name.as_deref(), Some("example-icon"));
        assert_eq!(item.tooltip.as_deref(), Some("Ready"));
        assert!(item.has_menu);
    }

    #[test]
    fn battery_widget_polls_a_device_and_degrades_without_upower() {
        let mut widget = BatteryWidget {
            source: Box::new(FixedBattery(charging_device())),
        };
        assert_eq!(widget.id(), WidgetId::Battery);
        match widget.poll_snapshot().expect("poll") {
            WidgetSnapshot::Battery(snapshot) => {
                assert!(snapshot.present);
                assert_eq!(snapshot.percentage, 40.0);
            }
            other => panic!("unexpected snapshot {other:?}"),
        }
        let error = widget
            .handle_action(WidgetAction::ToggleWifi)
            .expect_err("action");
        assert!(error.to_string().contains("battery widget"));

        let mut missing = BatteryWidget {
            source: Box::new(FailingBattery),
        };
        assert_eq!(
            missing.poll_snapshot().expect("poll"),
            WidgetSnapshot::Battery(battery_unavailable())
        );
    }

    #[test]
    fn bluetooth_widget_degrades_to_an_unpowered_list() {
        let mut missing = BluetoothBatteryWidget {
            source: Box::new(FailingBluetooth),
        };
        assert_eq!(missing.id(), WidgetId::BluetoothBattery);
        assert_eq!(
            missing.poll_snapshot().expect("poll"),
            WidgetSnapshot::BluetoothBattery(bluetooth_unavailable())
        );
        assert!(
            missing
                .handle_action(WidgetAction::ToggleBluetooth)
                .is_err()
        );
    }

    #[test]
    fn quick_settings_toggle_wifi_bluetooth_and_dnd() {
        let memory = MemoryQuick {
            reading: QuickSettingsReading {
                wifi_enabled: true,
                wifi_ssid: Some("cafe".to_owned()),
                bluetooth_enabled: false,
                display_notifications: Some(true),
                notifications_inhibited: None,
            },
            ..MemoryQuick::default()
        };
        let mut widget = QuickSettingsWidget {
            source: Box::new(memory),
        };
        assert_eq!(widget.id(), WidgetId::QuickSettings);
        widget
            .handle_action(WidgetAction::ToggleWifi)
            .expect("wifi");
        widget
            .handle_action(WidgetAction::ToggleBluetooth)
            .expect("bluetooth");
        widget.handle_action(WidgetAction::ToggleDnd).expect("dnd");
        match widget.poll_snapshot().expect("poll") {
            WidgetSnapshot::QuickSettings(snapshot) => {
                assert!(!snapshot.wifi_enabled);
                assert_eq!(snapshot.wifi_ssid, None);
                assert!(snapshot.bluetooth_enabled);
                assert!(snapshot.dnd_enabled);
                assert_eq!(snapshot.brightness_percent, None);
            }
            other => panic!("unexpected snapshot {other:?}"),
        }
        let error = widget
            .handle_action(WidgetAction::SetBrightnessPercent(40.0))
            .expect_err("brightness");
        assert!(error.to_string().contains("quick settings"));
    }

    #[test]
    fn quick_settings_dnd_toggle_fails_when_no_source_is_readable() {
        let mut widget = QuickSettingsWidget {
            source: Box::new(MemoryQuick::default()),
        };
        let error = widget
            .handle_action(WidgetAction::ToggleDnd)
            .expect_err("dnd");
        assert!(error.to_string().contains("unavailable"));
    }

    #[test]
    fn quick_settings_poll_degrades_when_the_source_fails() {
        let mut widget = QuickSettingsWidget {
            source: Box::new(MemoryQuick {
                fail_read: true,
                ..MemoryQuick::default()
            }),
        };
        assert_eq!(
            widget.poll_snapshot().expect("poll"),
            WidgetSnapshot::QuickSettings(quick_unavailable())
        );
    }

    fn tray_entry(service: &str, title: &str) -> ListedTrayItem {
        ListedTrayItem {
            item: iskele_core::TrayItem {
                service: service.to_owned(),
                title: title.to_owned(),
                icon_name: None,
                tooltip: None,
                has_menu: false,
            },
            path: "/StatusNotifierItem".to_owned(),
        }
    }

    #[test]
    fn tray_listing_sorts_by_service_then_title() {
        let mut listed = vec![
            tray_entry("org.example.B", "Second"),
            tray_entry("org.example.A", "Zebra"),
            tray_entry("org.example.A", "Alpha"),
        ];
        sort_listed(&mut listed);
        let titles: Vec<&str> = listed
            .iter()
            .map(|entry| entry.item.title.as_str())
            .collect();
        assert_eq!(titles, ["Alpha", "Zebra", "Second"]);
    }

    #[test]
    fn tray_widget_returns_items_and_forwards_activation() {
        let activations = Arc::new(Mutex::new(Vec::new()));
        let mut widget = TrayWidget {
            source: Box::new(MemoryTray {
                items: vec![iskele_core::TrayItem {
                    service: "org.example.A".to_owned(),
                    title: "Mail".to_owned(),
                    icon_name: Some("mail".to_owned()),
                    tooltip: Some("Inbox".to_owned()),
                    has_menu: true,
                }],
                fail_read: false,
                activations: Arc::clone(&activations),
            }),
        };
        assert_eq!(widget.id(), WidgetId::Tray);
        match widget.poll_snapshot().expect("poll") {
            WidgetSnapshot::Tray(snapshot) => {
                assert_eq!(snapshot.items.len(), 1);
                assert_eq!(snapshot.items[0].title, "Mail");
                assert!(snapshot.items[0].has_menu);
            }
            other => panic!("unexpected snapshot {other:?}"),
        }
        widget
            .handle_action(WidgetAction::TrayActivate {
                service: "org.example.A".to_owned(),
                x: 12,
                y: 40,
            })
            .expect("activate");
        assert_eq!(
            activations.lock().expect("activations").as_slice(),
            [("org.example.A".to_owned(), 12, 40)]
        );
        assert!(
            widget
                .handle_action(WidgetAction::TrayActivate {
                    service: String::new(),
                    x: 0,
                    y: 0,
                })
                .is_err()
        );
        assert!(widget.handle_action(WidgetAction::ToggleWifi).is_err());

        let mut missing = TrayWidget {
            source: Box::new(MemoryTray {
                items: Vec::new(),
                fail_read: true,
                activations: Arc::new(Mutex::new(Vec::new())),
            }),
        };
        assert_eq!(
            missing.poll_snapshot().expect("poll"),
            WidgetSnapshot::Tray(iskele_core::TraySnapshot { items: Vec::new() })
        );
        assert!(
            missing
                .handle_action(WidgetAction::TrayActivate {
                    service: "org.example.A".to_owned(),
                    x: 1,
                    y: 2,
                })
                .is_err()
        );
    }
}
