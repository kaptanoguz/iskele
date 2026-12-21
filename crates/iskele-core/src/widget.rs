//! Non-AI widget identifiers, snapshots, actions, and provider contracts.

use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Built-in widget identifiers (non-AI full package).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetId {
    Clock,
    Weather,
    DayProgress,
    Stopwatch,
    Countdown,
    Focus,
    SystemStats,
    NetSpeed,
    Battery,
    BluetoothBattery,
    Storage,
    Media,
    Audio,
    QuickSettings,
    KeyboardLayout,
    Screenshot,
    Tray,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockSnapshot {
    pub formatted_time: String,
    pub formatted_date: String,
    pub weekday: String,
    pub epoch_secs: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherForecastDay {
    pub date: String,
    pub temp_min_c: f32,
    pub temp_max_c: f32,
    pub weather_code: u16,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherSnapshot {
    pub location: String,
    pub temperature_c: f32,
    pub feels_like_c: f32,
    pub humidity_pct: u8,
    pub wind_kmh: f32,
    pub weather_code: u16,
    pub summary: String,
    pub forecast: Vec<WeatherForecastDay>,
    pub updated_epoch_secs: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayProgressSnapshot {
    pub day_progress_ratio: f32,
    pub year_progress_ratio: f32,
    pub remaining_day_minutes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopwatchSnapshot {
    pub running: bool,
    pub elapsed_ms: u64,
    pub laps_ms: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CountdownSnapshot {
    pub running: bool,
    pub total_secs: u64,
    pub remaining_secs: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusPhase {
    #[default]
    Idle,
    Work,
    ShortBreak,
    LongBreak,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusSnapshot {
    pub phase: FocusPhase,
    pub remaining_secs: u64,
    pub dnd_active: bool,
    pub completed_sessions: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemStatsSnapshot {
    pub cpu_percent: f32,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    pub cpu_temp_c: Option<f32>,
    pub gpu_percent: Option<f32>,
    pub gpu_temp_c: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetSpeedSnapshot {
    pub interface: String,
    pub rx_bytes_per_sec: u64,
    pub tx_bytes_per_sec: u64,
    pub connected: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatteryStatus {
    Charging,
    Discharging,
    Full,
    NotCharging,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatterySnapshot {
    pub present: bool,
    pub percentage: f32,
    pub status: BatteryStatus,
    pub time_to_empty_secs: Option<u64>,
    pub time_to_full_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothDeviceBattery {
    pub address: String,
    pub name: String,
    pub icon: Option<String>,
    pub percentage: Option<u8>,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothBatterySnapshot {
    pub adapter_powered: bool,
    pub devices: Vec<BluetoothDeviceBattery>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageMount {
    pub mount_point: String,
    pub label: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageSnapshot {
    pub mounts: Vec<StorageMount>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaPlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaSnapshot {
    pub player_name: String,
    pub status: MediaPlaybackStatus,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_path: Option<PathBuf>,
    pub position_secs: u64,
    pub duration_secs: u64,
    /// Normalized spectrum / waveform bars (`0.0..=1.0`) for compact media mode.
    pub waveform_bars: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSinkInfo {
    pub id: String,
    pub description: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSnapshot {
    pub volume_percent: f32,
    pub muted: bool,
    pub sinks: Vec<AudioSinkInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct QuickSettingsSnapshot {
    pub wifi_enabled: bool,
    pub wifi_ssid: Option<String>,
    pub bluetooth_enabled: bool,
    pub brightness_percent: Option<f32>,
    pub dnd_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardLayoutSnapshot {
    pub current_short: String,
    pub current_name: String,
    pub layouts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotMode {
    Fullscreen,
    Region,
    ActiveWindow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotSnapshot {
    pub last_saved_path: Option<PathBuf>,
    pub available_backend: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrayItem {
    pub service: String,
    pub title: String,
    pub icon_name: Option<String>,
    pub tooltip: Option<String>,
    pub has_menu: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraySnapshot {
    pub items: Vec<TrayItem>,
}

/// Tagged union of all widget state snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "widget", content = "data", rename_all = "snake_case")]
pub enum WidgetSnapshot {
    Clock(ClockSnapshot),
    Weather(WeatherSnapshot),
    DayProgress(DayProgressSnapshot),
    Stopwatch(StopwatchSnapshot),
    Countdown(CountdownSnapshot),
    Focus(FocusSnapshot),
    SystemStats(SystemStatsSnapshot),
    NetSpeed(NetSpeedSnapshot),
    Battery(BatterySnapshot),
    BluetoothBattery(BluetoothBatterySnapshot),
    Storage(StorageSnapshot),
    Media(MediaSnapshot),
    Audio(AudioSnapshot),
    QuickSettings(QuickSettingsSnapshot),
    KeyboardLayout(KeyboardLayoutSnapshot),
    Screenshot(ScreenshotSnapshot),
    Tray(TraySnapshot),
}

/// User-triggered actions dispatched from dock/flyout UI to widget backends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", content = "payload", rename_all = "snake_case")]
pub enum WidgetAction {
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
    MediaSeekSecs(i64),
    SetVolumePercent(f32),
    ToggleMute,
    SelectAudioSink(String),
    ToggleWifi,
    ToggleBluetooth,
    SetBrightnessPercent(f32),
    ToggleDnd,
    StopwatchStartPause,
    StopwatchLap,
    StopwatchReset,
    CountdownStartSecs(u64),
    CountdownPause,
    CountdownReset,
    FocusStartWorkSecs(u64),
    FocusStop,
    NextKeyboardLayout,
    CaptureScreenshot(ScreenshotMode),
    TrayActivate { service: String, x: i32, y: i32 },
    RefreshWeather,
    SetWeatherCity(String),
}

/// Backend provider interface implemented by each widget module in `iskele-widgets`.
pub trait WidgetProvider: Send + Sync {
    fn id(&self) -> WidgetId;
    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot>;
    fn handle_action(&mut self, action: WidgetAction) -> Result<()>;
}
