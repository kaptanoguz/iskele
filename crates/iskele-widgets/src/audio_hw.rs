//! PipeWire/PulseAudio volume, sysfs brightness, and XKB keyboard layout.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). This module is the hardware
//! half of the non-AI widget backends:
//!
//! - [`AudioWidget`] serves `WidgetId::Audio`. It reads the default sink's
//!   volume and mute state plus the sink list, and handles `SetVolumePercent`,
//!   `ToggleMute`, and `SelectAudioSink`.
//! - [`BrightnessHelper`] reads `/sys/class/backlight` and, when that class is
//!   empty, `ddcutil`. [`fill_quick_settings_brightness`] copies the percent
//!   onto a [`QuickSettingsSnapshot`]. `SetBrightnessPercent` writes the same
//!   device. Quick settings itself lives in `dbus_sys`, which this change does
//!   not edit.
//! - [`KeyboardLayoutWidget`] serves `WidgetId::KeyboardLayout` from
//!   `setxkbmap -query`. `NextKeyboardLayout` cycles the list.
//!
//! Production shells out to `wpctl` (preferred), `pactl`, `ddcutil`,
//! `setxkbmap`, `xkb-switch`, and `xkblayout-state`. Parsers and widget tests
//! use fixture text and in-memory fakes, so they do not need audio hardware, a
//! backlight, or an X server. No AI providers and no `unsafe`.

use crate::screenshot::ScreenshotEnvironment;
use crate::screenshot::ScreenshotWidget;
use iskele_core::{
    AudioSinkInfo, AudioSnapshot, IskeleError, KeyboardLayoutSnapshot, QuickSettingsSnapshot,
    Result, WidgetAction, WidgetId, WidgetProvider, WidgetSnapshot,
};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use zbus::proxy::CacheProperties;

const BACKLIGHT_CLASS: &str = "/sys/class/backlight";
const BRIGHTNESS_DBUS_TIMEOUT: Duration = Duration::from_millis(750);
const LOGIND_SERVICE: &str = "org.freedesktop.login1";
const LOGIND_SESSION_AUTO_PATH: &str = "/org/freedesktop/login1/session/auto";
const LOGIND_SESSION_IFACE: &str = "org.freedesktop.login1.Session";
const CINNAMON_POWER_SERVICE: &str = "org.cinnamon.SettingsDaemon.Power";
const CINNAMON_POWER_PATH: &str = "/org/cinnamon/SettingsDaemon/Power";
const CINNAMON_POWER_SCREEN_IFACE: &str = "org.cinnamon.SettingsDaemon.Power.Screen";

// --- Audio -------------------------------------------------------------------

/// One mixer sink, including the volume fields the snapshot does not store.
#[derive(Debug, Clone, PartialEq)]
pub struct MixerSink {
    /// Id, description, and whether this sink is the default.
    pub info: AudioSinkInfo,
    /// Channel-average volume. `0` when the backend did not report one.
    pub volume_percent: f32,
    /// Hardware mute flag. The volume percent stays at its unmuted level.
    pub muted: bool,
    /// `false` when a `wpctl status` line had no `vol:` field.
    pub volume_known: bool,
}

impl MixerSink {
    /// Build a sink whose volume was reported by the backend.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        volume_percent: f32,
        muted: bool,
        is_default: bool,
    ) -> Self {
        let id = id.into();
        let description = description.into();
        let description = if description.is_empty() {
            id.clone()
        } else {
            description
        };
        Self {
            info: AudioSinkInfo {
                id,
                description,
                is_default,
            },
            volume_percent,
            muted,
            volume_known: true,
        }
    }
}

/// Change applied to one sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MixerCommand {
    /// Absolute volume, already clamped to `0..=100`.
    SetVolume { id: String, percent: u8 },
    /// Explicit mute flag (`1` / `0` on the command line).
    SetMuted { id: String, muted: bool },
    /// Make this sink the default.
    SetDefault { id: String },
}

/// Which command-line mixer is on `PATH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerTool {
    /// PipeWire `wpctl`.
    Wpctl,
    /// PulseAudio / pipewire-pulse `pactl`.
    Pactl,
}

/// `wpctl` when it is listed, otherwise `pactl`.
#[must_use]
pub fn select_mixer(programs: &[&str]) -> Option<MixerTool> {
    if programs.contains(&"wpctl") {
        Some(MixerTool::Wpctl)
    } else if programs.contains(&"pactl") {
        Some(MixerTool::Pactl)
    } else {
        None
    }
}

/// Clamp a finite percent into `0..=100`, rounding to the nearest integer.
pub fn clamp_percent(percent: f32) -> Result<u8> {
    finite_percent(percent, "audio: volume percent must be a finite number")
}

fn finite_percent(percent: f32, message: &str) -> Result<u8> {
    if !percent.is_finite() {
        return Err(widget_err(message));
    }
    let rounded = percent.clamp(0.0, 100.0).round();
    Ok(u8::try_from(rounded as u16).unwrap_or(100))
}

/// Arguments for `pactl`, without the program name.
#[must_use]
pub fn pactl_command(command: &MixerCommand) -> Vec<String> {
    match command {
        MixerCommand::SetVolume { id, percent } => {
            vec!["set-sink-volume".into(), id.clone(), format!("{percent}%")]
        }
        MixerCommand::SetMuted { id, muted } => {
            vec![
                "set-sink-mute".into(),
                id.clone(),
                u8::from(*muted).to_string(),
            ]
        }
        MixerCommand::SetDefault { id } => vec!["set-default-sink".into(), id.clone()],
    }
}

/// Arguments for `wpctl`, without the program name.
#[must_use]
pub fn wpctl_command(command: &MixerCommand) -> Vec<String> {
    match command {
        MixerCommand::SetVolume { id, percent } => {
            vec!["set-volume".into(), id.clone(), format!("{percent}%")]
        }
        MixerCommand::SetMuted { id, muted } => {
            vec!["set-mute".into(), id.clone(), u8::from(*muted).to_string()]
        }
        MixerCommand::SetDefault { id } => vec!["set-default".into(), id.clone()],
    }
}

/// `pactl get-default-sink` prints the name. `pactl info` prints `Default Sink:`.
#[must_use]
pub fn parse_default_sink_name(text: &str) -> String {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("Default Sink:") {
            return value.trim().to_owned();
        }
    }
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned()
}

/// Parse `pactl list sinks`. Sink inputs and other blocks are ignored.
///
/// Channel percentages on the `Volume:` line are averaged. `Base Volume` is
/// not part of that average. `default_name` marks `is_default`.
#[must_use]
pub fn parse_pactl_sinks(text: &str, default_name: &str) -> Vec<MixerSink> {
    let mut sinks = Vec::new();
    let mut current: Option<PartialSink> = None;
    let mut in_volume = false;
    for line in text.lines() {
        if line.starts_with(char::is_whitespace) {
            if let Some(sink) = current.as_mut() {
                apply_pactl_property(sink, line.trim(), &mut in_volume);
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        push_pactl_sink(&mut sinks, current.take());
        in_volume = false;
        if is_sink_header(trimmed) {
            current = Some(PartialSink::default());
        }
    }
    push_pactl_sink(&mut sinks, current.take());
    let default_name = default_name.trim();
    if !default_name.is_empty() {
        for sink in &mut sinks {
            sink.info.is_default = sink.info.id == default_name;
        }
    }
    sinks
}

#[derive(Debug, Default)]
struct PartialSink {
    name: String,
    description: String,
    muted: bool,
    saw_volume: bool,
    percents: Vec<f32>,
}

fn is_sink_header(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("Sink #") else {
        return false;
    };
    rest.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn apply_pactl_property(sink: &mut PartialSink, trimmed: &str, in_volume: &mut bool) {
    if starts_with_ascii_uppercase(trimmed) {
        *in_volume = false;
        if let Some(value) = keyed_value(trimmed, "Name") {
            value.clone_into(&mut sink.name);
        } else if let Some(value) = keyed_value(trimmed, "Description") {
            value.clone_into(&mut sink.description);
        } else if let Some(value) = keyed_value(trimmed, "Mute") {
            sink.muted = parse_mute(value);
        } else if trimmed.starts_with("Volume:") {
            sink.saw_volume = true;
            sink.percents.extend(percents_in(trimmed));
            *in_volume = true;
        }
        return;
    }
    if *in_volume {
        sink.percents.extend(percents_in(trimmed));
    }
}

fn push_pactl_sink(sinks: &mut Vec<MixerSink>, partial: Option<PartialSink>) {
    let Some(partial) = partial else {
        return;
    };
    if partial.name.is_empty() {
        return;
    }
    let mut sink = MixerSink::new(
        partial.name,
        partial.description,
        average_percent(&partial.percents),
        partial.muted,
        false,
    );
    sink.volume_known = partial.saw_volume;
    sinks.push(sink);
}

fn keyed_value<'a>(trimmed: &'a str, key: &str) -> Option<&'a str> {
    let rest = trimmed.strip_prefix(key)?.trim_start();
    Some(rest.strip_prefix(':')?.trim())
}

fn parse_mute(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "yes" | "true" | "on" | "1"
    )
}

fn percents_in(line: &str) -> Vec<f32> {
    let bytes = line.as_bytes();
    let mut values = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        if index < bytes.len() && bytes[index] == b'%' {
            if let Ok(value) = line[start..index].parse::<f32>() {
                if value.is_finite() {
                    values.push(value);
                }
            }
            index += 1;
        }
    }
    values
}

fn average_percent(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let sum: f32 = values.iter().sum();
    sum / values.len() as f32
}

fn starts_with_ascii_uppercase(text: &str) -> bool {
    text.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

/// Parse the `Sinks:` section of `wpctl status`. Sources and devices are skipped.
///
/// A leading `*` marks the default sink. `vol:` is a linear gain (`0.40` is
/// 40%). Values above `1.0` stay above 100% so the snapshot can show overdrive.
#[must_use]
pub fn parse_wpctl_status(text: &str) -> Vec<MixerSink> {
    let mut in_sinks = false;
    let mut sinks = Vec::new();
    for line in text.lines() {
        if let Some(section) = wpctl_section(line) {
            in_sinks = section == "Sinks";
            continue;
        }
        if in_sinks {
            if let Some(sink) = parse_wpctl_sink_line(line) {
                sinks.push(sink);
            }
        }
    }
    sinks
}

fn wpctl_section(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.contains('─') || !trimmed.ends_with(':') {
        return None;
    }
    let name = trimmed.trim_end_matches(':').trim();
    let name = name.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
    let name = name.trim();
    if name.is_empty() { None } else { Some(name) }
}

fn parse_wpctl_sink_line(line: &str) -> Option<MixerSink> {
    let (start, end) = wpctl_id_span(line)?;
    let id = line[start..end].to_owned();
    let is_default = line[..start].contains('*');
    let rest = line[end + 2..].trim();
    let (description, bracket) = split_bracket(rest);
    let (volume, muted) = bracket.map_or((None, false), volume_from_bracket);
    let mut sink = MixerSink::new(id, description, volume.unwrap_or(0.0), muted, is_default);
    sink.volume_known = volume.is_some();
    if volume.is_none() {
        sink.volume_percent = 0.0;
    }
    Some(sink)
}

fn wpctl_id_span(line: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if bytes.get(index) == Some(&b'.') && bytes.get(index + 1) == Some(&b' ') {
                return Some((start, index));
            }
            continue;
        }
        index += 1;
    }
    None
}

fn split_bracket(rest: &str) -> (&str, Option<&str>) {
    let Some(start) = rest.rfind('[') else {
        return (rest.trim(), None);
    };
    let Some(end) = rest[start..].find(']') else {
        return (rest.trim(), None);
    };
    let bracket = &rest[start + 1..start + end];
    (rest[..start].trim(), Some(bracket))
}

fn volume_from_bracket(bracket: &str) -> (Option<f32>, bool) {
    let muted = bracket.to_ascii_lowercase().contains("muted");
    let Some(after) = bracket.split("vol:").nth(1) else {
        return (None, muted);
    };
    let token: String = after
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '%')
        .collect();
    (ratio_to_percent(&token), muted)
}

/// `wpctl get-volume` prints `Volume: 0.63` or `Volume: 0.63 [MUTED]`.
#[must_use]
pub fn parse_wpctl_get_volume(text: &str) -> Option<(f32, bool)> {
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("Volume:") else {
            continue;
        };
        let muted = rest.to_ascii_lowercase().contains("muted");
        let token: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '%')
            .collect();
        return ratio_to_percent(&token).map(|percent| (percent, muted));
    }
    None
}

/// Fill a sink from `wpctl get-volume` text. Returns `false` when the text has
/// no volume.
pub fn apply_wpctl_get_volume(sink: &mut MixerSink, text: &str) -> bool {
    let Some((percent, muted)) = parse_wpctl_get_volume(text) else {
        return false;
    };
    sink.volume_percent = percent;
    sink.muted = muted;
    sink.volume_known = true;
    true
}

/// Convert a `wpctl` ratio (`0.40`, `1.25`) or an explicit `50%` token.
#[must_use]
pub fn ratio_to_percent(token: &str) -> Option<f32> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if let Some(percent) = token.strip_suffix('%') {
        let value: f32 = percent.parse().ok()?;
        return value.is_finite().then_some(value);
    }
    decimal_ratio_to_percent(token)
}

const RATIO_PLACES: [i64; 3] = [100, 10, 1];

fn decimal_ratio_to_percent(token: &str) -> Option<f32> {
    if token.starts_with('-') {
        return None;
    }
    let (whole, frac) = token.split_once('.').unwrap_or((token, ""));
    if whole.is_empty() || !whole.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let mut millis = 0_i64;
    for (index, ch) in frac.chars().take(3).enumerate() {
        let digit = i64::from(ch.to_digit(10)?);
        millis += digit * RATIO_PLACES[index];
    }
    if let Some(next) = frac.chars().nth(3) {
        if next.to_digit(10).unwrap_or(0) >= 5 {
            millis += 1;
        }
    }
    let tenths = whole.saturating_mul(1_000).saturating_add(millis);
    Some(tenths as f32 / 10.0)
}

/// Read and change the default sink and the sink list.
pub trait AudioControl: Send + Sync {
    /// Current sinks. An empty list means no mixer is available.
    fn sinks(&self) -> Result<Vec<MixerSink>>;

    /// Set one sink's absolute volume percent.
    fn set_volume(&self, id: &str, percent: u8) -> Result<()>;

    /// Set one sink's mute flag.
    fn set_muted(&self, id: &str, muted: bool) -> Result<()>;

    /// Make `id` the default sink.
    fn set_default(&self, id: &str) -> Result<()>;
}

/// `WidgetId::Audio` provider.
#[derive(Debug)]
pub struct AudioWidget<S> {
    source: S,
}

impl<S: AudioControl> AudioWidget<S> {
    #[must_use]
    pub fn new(source: S) -> Self {
        Self { source }
    }

    /// Read the mixer and build the dock snapshot.
    pub fn snapshot(&self) -> Result<AudioSnapshot> {
        Ok(snapshot_from(&self.source.sinks()?))
    }

    fn set_volume_percent(&self, percent: f32) -> Result<()> {
        let percent = clamp_percent(percent)?;
        let sinks = self.source.sinks()?;
        let id = default_sink(&sinks)
            .map(|sink| sink.info.id.clone())
            .ok_or_else(|| widget_err("audio: no sink"))?;
        self.source.set_volume(&id, percent)
    }

    fn toggle_mute(&self) -> Result<()> {
        let sinks = self.source.sinks()?;
        let sink = default_sink(&sinks).ok_or_else(|| widget_err("audio: no sink"))?;
        self.source.set_muted(&sink.info.id, !sink.muted)
    }

    fn select_sink(&self, id: &str) -> Result<()> {
        let sinks = self.source.sinks()?;
        if sinks.iter().any(|sink| sink.info.id == id) {
            self.source.set_default(id)
        } else {
            Err(IskeleError::NotFound(format!("audio sink {id}")))
        }
    }
}

impl<S: AudioControl> WidgetProvider for AudioWidget<S> {
    fn id(&self) -> WidgetId {
        WidgetId::Audio
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        Ok(WidgetSnapshot::Audio(self.snapshot()?))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        match action {
            WidgetAction::SetVolumePercent(percent) => self.set_volume_percent(percent),
            WidgetAction::ToggleMute => self.toggle_mute(),
            WidgetAction::SelectAudioSink(id) => self.select_sink(&id),
            _ => Err(widget_err("audio does not handle this action")),
        }
    }
}

fn snapshot_from(sinks: &[MixerSink]) -> AudioSnapshot {
    let default = default_sink(sinks);
    AudioSnapshot {
        volume_percent: default.map_or(0.0, |sink| sink.volume_percent),
        muted: default.is_some_and(|sink| sink.muted),
        sinks: sinks.iter().map(|sink| sink.info.clone()).collect(),
    }
}

fn default_sink(sinks: &[MixerSink]) -> Option<&MixerSink> {
    sinks
        .iter()
        .find(|sink| sink.info.is_default)
        .or_else(|| sinks.first())
}

/// Production mixer. Uses `wpctl` when that binary is on `PATH`, otherwise
/// `pactl`. With neither tool, reads return an empty sink list.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemAudio;

impl SystemAudio {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl AudioControl for SystemAudio {
    fn sinks(&self) -> Result<Vec<MixerSink>> {
        match select_mixer(&installed(&["wpctl", "pactl"])) {
            Some(MixerTool::Wpctl) => read_wpctl(),
            Some(MixerTool::Pactl) => read_pactl(),
            None => Ok(Vec::new()),
        }
    }

    fn set_volume(&self, id: &str, percent: u8) -> Result<()> {
        apply_mixer(&MixerCommand::SetVolume {
            id: id.to_owned(),
            percent,
        })
    }

    fn set_muted(&self, id: &str, muted: bool) -> Result<()> {
        apply_mixer(&MixerCommand::SetMuted {
            id: id.to_owned(),
            muted,
        })
    }

    fn set_default(&self, id: &str) -> Result<()> {
        apply_mixer(&MixerCommand::SetDefault { id: id.to_owned() })
    }
}

fn apply_mixer(command: &MixerCommand) -> Result<()> {
    match select_mixer(&installed(&["wpctl", "pactl"])) {
        Some(MixerTool::Wpctl) => run_status("wpctl", &wpctl_command(command)),
        Some(MixerTool::Pactl) => run_status("pactl", &pactl_command(command)),
        None => Err(widget_err("audio: wpctl and pactl are unavailable")),
    }
}

fn read_wpctl() -> Result<Vec<MixerSink>> {
    let text = run_text("wpctl", &["status".to_owned()])?;
    let mut sinks = parse_wpctl_status(&text);
    for sink in &mut sinks {
        if sink.volume_known {
            continue;
        }
        let Ok(volume_text) = run_text("wpctl", &["get-volume".to_owned(), sink.info.id.clone()])
        else {
            continue;
        };
        apply_wpctl_get_volume(sink, &volume_text);
    }
    Ok(sinks)
}

fn read_pactl() -> Result<Vec<MixerSink>> {
    let list = run_text("pactl", &["list".to_owned(), "sinks".to_owned()])?;
    let default_name = match run_text("pactl", &["get-default-sink".to_owned()]) {
        Ok(text) => parse_default_sink_name(&text),
        Err(_) => String::new(),
    };
    Ok(parse_pactl_sinks(&list, &default_name))
}

// --- Brightness --------------------------------------------------------------

/// One backlight device read from sysfs or a fixture tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacklightNode {
    /// Directory name under `/sys/class/backlight`.
    pub name: String,
    /// Current level, preferring `actual_brightness`.
    pub current: u64,
    /// `max_brightness`. Zero is unusable.
    pub max: u64,
}

/// `name` looks like a keyboard backlight (`kbd` or `keyboard`).
#[must_use]
pub fn is_keyboard_backlight(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("kbd") || lower.contains("keyboard")
}

/// Panel backlight with the highest max, skipping keyboard devices when a
/// panel exists. Ties break toward the alphabetically first name.
#[must_use]
pub fn select_backlight(nodes: &[BacklightNode]) -> Option<usize> {
    best_backlight(nodes, true).or_else(|| best_backlight(nodes, false))
}

fn best_backlight(nodes: &[BacklightNode], skip_keyboard: bool) -> Option<usize> {
    nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.max > 0 && (!skip_keyboard || !is_keyboard_backlight(&node.name)))
        .max_by(|(_, left), (_, right)| {
            left.max
                .cmp(&right.max)
                .then_with(|| right.name.cmp(&left.name))
        })
        .map(|(index, _)| index)
}

/// First unsigned integer in a sysfs brightness file.
#[must_use]
pub fn parse_sysfs_level(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse().ok()
}

/// Build backlight nodes from `name/file` fixture entries.
///
/// `actual_brightness` wins over `brightness`. A device without
/// `max_brightness` is skipped.
#[must_use]
pub fn backlights_from_sysfs_tree(files: &[(&str, &str)]) -> Vec<BacklightNode> {
    let mut names: Vec<&str> = files
        .iter()
        .filter_map(|(path, _)| path.split_once('/').map(|(name, _)| name))
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut nodes = Vec::new();
    for name in names {
        let Some(max) = file_text(files, name, "max_brightness").and_then(parse_sysfs_level) else {
            continue;
        };
        let current = file_text(files, name, "actual_brightness")
            .and_then(parse_sysfs_level)
            .or_else(|| file_text(files, name, "brightness").and_then(parse_sysfs_level));
        let Some(current) = current else {
            continue;
        };
        nodes.push(BacklightNode {
            name: name.to_owned(),
            current,
            max,
        });
    }
    nodes
}

fn file_text<'a>(files: &'a [(&str, &str)], name: &str, leaf: &str) -> Option<&'a str> {
    let suffix = format!("{name}/{leaf}");
    files
        .iter()
        .find(|(path, _)| *path == suffix)
        .map(|(_, text)| *text)
}

/// Percent with one decimal place, rounded. `None` when `max` is zero.
#[must_use]
pub fn levels_to_percent(current: u64, max: u64) -> Option<f32> {
    if max == 0 {
        return None;
    }
    let current = current.min(max);
    let tenths = current.saturating_mul(1_000).saturating_add(max / 2) / max;
    Some(tenths as f32 / 10.0)
}

/// Level for `percent` on a device whose maximum is `max`, rounded.
pub fn percent_to_level(percent: f32, max: u64) -> Result<u64> {
    let percent = u64::from(finite_percent(
        percent,
        "brightness: percent must be a finite number",
    )?);
    if max == 0 {
        return Err(widget_err("brightness: max brightness is zero"));
    }
    Ok(percent.saturating_mul(max).saturating_add(50) / 100)
}

/// `ddcutil getvcp 10`, verbose or `--brief` (`VCP 10 C <current> <max>`).
#[must_use]
pub fn parse_ddcutil_brightness(text: &str) -> Option<(u64, u64)> {
    parse_ddcutil_verbose(text).or_else(|| text.lines().find_map(parse_ddcutil_brief_line))
}

fn parse_ddcutil_verbose(text: &str) -> Option<(u64, u64)> {
    let lower = text.to_ascii_lowercase();
    let current = integer_after(&lower, "current value =")?;
    let max = integer_after(&lower, "max value =")?;
    nonzero_pair(current, max)
}

fn parse_ddcutil_brief_line(line: &str) -> Option<(u64, u64)> {
    let mut parts = line.split_whitespace();
    if !parts.next()?.eq_ignore_ascii_case("vcp") {
        return None;
    }
    let code = parts.next()?;
    if code != "10" && !code.eq_ignore_ascii_case("0x10") {
        return None;
    }
    let _kind = parts.next()?;
    let current: u64 = parts.next()?.parse().ok()?;
    let max: u64 = parts.next()?.parse().ok()?;
    nonzero_pair(current, max)
}

fn integer_after(text: &str, marker: &str) -> Option<u64> {
    let rest = text.split(marker).nth(1)?;
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn nonzero_pair(current: u64, max: u64) -> Option<(u64, u64)> {
    (max > 0).then_some((current.min(max), max))
}

/// Backlight class listing plus the optional `ddcutil` fallback.
pub trait BrightnessSource: Send + Sync {
    /// Sysfs backlight devices. Missing class is an empty list, not an error.
    fn backlights(&self) -> Result<Vec<BacklightNode>>;

    /// Write `level` to `name/brightness`.
    fn write_backlight(&self, name: &str, level: u64) -> Result<()>;

    /// `(current, max)` from `ddcutil getvcp 10`, or `None` when it is unavailable.
    fn ddcutil_brightness(&self) -> Result<Option<(u64, u64)>>;

    /// `ddcutil setvcp 10 <value>`.
    fn set_ddcutil_brightness(&self, value: u64) -> Result<()>;
}

/// Brightness reader and `SetBrightnessPercent` handler for quick settings.
#[derive(Debug)]
pub struct BrightnessHelper<S> {
    source: S,
}

impl<S: BrightnessSource> BrightnessHelper<S> {
    #[must_use]
    pub fn new(source: S) -> Self {
        Self { source }
    }

    /// Current percent, or `None` when no panel and no DDC reading exist.
    pub fn percent(&self) -> Result<Option<f32>> {
        Ok(resolve(&self.source)?.map(|device| device.percent))
    }

    /// Write `percent` to the same device [`Self::percent`] would read.
    pub fn set_percent(&self, percent: f32) -> Result<()> {
        let Some(device) = resolve(&self.source)? else {
            return Err(widget_err("brightness: no backlight device"));
        };
        let level = percent_to_level(percent, device.max)?;
        match device.kind {
            DeviceKind::Sysfs(name) => self.source.write_backlight(&name, level),
            DeviceKind::Ddc => self.source.set_ddcutil_brightness(level),
        }
    }

    /// Apply `SetBrightnessPercent`. Other actions return `Ok(false)`.
    pub fn apply_action(&self, action: &WidgetAction) -> Result<bool> {
        match action {
            WidgetAction::SetBrightnessPercent(percent) => {
                self.set_percent(*percent)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

/// Copy the backlight percent onto `snapshot`, leaving the other fields as they
/// are. A missing device stores `None`.
pub fn fill_quick_settings_brightness(
    snapshot: &mut QuickSettingsSnapshot,
    source: &impl BrightnessSource,
) -> Result<()> {
    snapshot.brightness_percent = resolve(source)?.map(|device| device.percent);
    Ok(())
}

struct ResolvedBrightness {
    kind: DeviceKind,
    max: u64,
    percent: f32,
}

enum DeviceKind {
    Sysfs(String),
    Ddc,
}

fn resolve(source: &impl BrightnessSource) -> Result<Option<ResolvedBrightness>> {
    let nodes = source.backlights()?;
    if let Some(index) = select_backlight(&nodes) {
        let node = &nodes[index];
        let percent = levels_to_percent(node.current, node.max)
            .ok_or_else(|| widget_err("brightness: max brightness is zero"))?;
        return Ok(Some(ResolvedBrightness {
            kind: DeviceKind::Sysfs(node.name.clone()),
            max: node.max,
            percent,
        }));
    }
    if let Some((current, max)) = source.ddcutil_brightness()? {
        let percent = levels_to_percent(current, max)
            .ok_or_else(|| widget_err("brightness: max brightness is zero"))?;
        return Ok(Some(ResolvedBrightness {
            kind: DeviceKind::Ddc,
            max,
            percent,
        }));
    }
    Ok(None)
}

/// Convert a raw `(level, max)` backlight reading to a rounded integer percent `0..=100`.
fn level_to_percent_u32(level: u64, max: u64) -> Option<u32> {
    if max == 0 {
        return None;
    }
    let clamped = level.min(max);
    let pct = clamped
        .saturating_mul(100)
        .saturating_add(max / 2)
        .checked_div(max)?
        .min(100);
    u32::try_from(pct).ok()
}

fn write_backlight_chain<FSys, FLogind, FCinnamon, FBctl>(
    try_sysfs: FSys,
    try_logind: FLogind,
    try_cinnamon: FCinnamon,
    try_brightnessctl: FBctl,
) -> Result<()>
where
    FSys: FnOnce() -> Result<()>,
    FLogind: FnOnce() -> Result<()>,
    FCinnamon: FnOnce() -> Result<()>,
    FBctl: FnOnce() -> Result<()>,
{
    let sysfs_err = match try_sysfs() {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    let logind_err = match try_logind() {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    let cinnamon_err = match try_cinnamon() {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    let bctl_err = match try_brightnessctl() {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    Err(widget_err(format!(
        "brightness: failed to write backlight (sysfs: {sysfs_err}; logind: {logind_err}; cinnamon: {cinnamon_err}; brightnessctl: {bctl_err})"
    )))
}

fn write_backlight_logind(name: &str, level: u64) -> Result<()> {
    let level_u32 =
        u32::try_from(level).map_err(|_| widget_err("brightness: level exceeds u32"))?;
    zbus::block_on(async {
        let conn = zbus::connection::Builder::system()
            .method_timeout(BRIGHTNESS_DBUS_TIMEOUT)
            .build()
            .await?;
        let proxy = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&conn)
            .destination(LOGIND_SERVICE)
            .path(LOGIND_SESSION_AUTO_PATH)
            .interface(LOGIND_SESSION_IFACE)
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        proxy
            .call::<_, _, ()>("SetBrightness", &("backlight", name, level_u32))
            .await
    })
    .map_err(|err| widget_err(format!("logind SetBrightness failed: {err}")))
}

fn write_backlight_cinnamon(name: &str, level: u64) -> Result<()> {
    let max_path = Path::new(BACKLIGHT_CLASS).join(name).join("max_brightness");
    let max =
        read_level(&max_path)?.ok_or_else(|| widget_err("brightness: max_brightness not found"))?;
    let pct = level_to_percent_u32(level, max)
        .ok_or_else(|| widget_err("brightness: max brightness is zero"))?;
    zbus::block_on(async {
        let conn = zbus::connection::Builder::session()
            .method_timeout(BRIGHTNESS_DBUS_TIMEOUT)
            .build()
            .await?;
        let proxy = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&conn)
            .destination(CINNAMON_POWER_SERVICE)
            .path(CINNAMON_POWER_PATH)
            .interface(CINNAMON_POWER_SCREEN_IFACE)
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        let _new_pct: u32 = proxy.call("SetPercentage", &(pct,)).await?;
        Ok::<(), zbus::Error>(())
    })
    .map_err(|err| widget_err(format!("cinnamon SetPercentage failed: {err}")))
}

fn write_backlight_brightnessctl(name: &str, level: u64) -> Result<()> {
    if !program_on_path("brightnessctl") {
        return Err(widget_err("brightnessctl is not on PATH"));
    }
    run_status(
        "brightnessctl",
        &[
            "-q".to_owned(),
            "-d".to_owned(),
            name.to_owned(),
            "set".to_owned(),
            level.to_string(),
        ],
    )
}

/// Production backlight source: `/sys/class/backlight` with D-Bus and `brightnessctl`
/// fallbacks plus optional `ddcutil`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemBrightness;

impl SystemBrightness {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl BrightnessSource for SystemBrightness {
    fn backlights(&self) -> Result<Vec<BacklightNode>> {
        let class = Path::new(BACKLIGHT_CLASS);
        let entries = match fs::read_dir(class) {
            Ok(entries) => entries,
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => {
                return Err(IskeleError::Io {
                    path: Some(class.to_path_buf()),
                    source,
                });
            }
        };
        let mut nodes = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| IskeleError::Io {
                path: Some(class.to_path_buf()),
                source,
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !safe_backlight_name(&name) {
                continue;
            }
            let dir = entry.path();
            let Some(max) = read_level(&dir.join("max_brightness"))? else {
                continue;
            };
            let current = match read_level(&dir.join("actual_brightness")) {
                Ok(Some(level)) => level,
                Ok(None) | Err(_) => match read_level(&dir.join("brightness")) {
                    Ok(Some(level)) => level,
                    _ => continue,
                },
            };
            nodes.push(BacklightNode { name, current, max });
        }
        nodes.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(nodes)
    }

    fn write_backlight(&self, name: &str, level: u64) -> Result<()> {
        if !safe_backlight_name(name) {
            return Err(widget_err("brightness: backlight name is not usable"));
        }
        let path = Path::new(BACKLIGHT_CLASS).join(name).join("brightness");
        write_backlight_chain(
            || {
                fs::write(&path, format!("{level}\n")).map_err(|source| IskeleError::Io {
                    path: Some(path),
                    source,
                })
            },
            || write_backlight_logind(name, level),
            || write_backlight_cinnamon(name, level),
            || write_backlight_brightnessctl(name, level),
        )
    }

    fn ddcutil_brightness(&self) -> Result<Option<(u64, u64)>> {
        if !program_on_path("ddcutil") {
            return Ok(None);
        }
        match run_text("ddcutil", &["getvcp".to_owned(), "10".to_owned()]) {
            Ok(text) => Ok(parse_ddcutil_brightness(&text)),
            Err(_) => Ok(None),
        }
    }

    fn set_ddcutil_brightness(&self, value: u64) -> Result<()> {
        run_status(
            "ddcutil",
            &["setvcp".to_owned(), "10".to_owned(), value.to_string()],
        )
    }
}

fn safe_backlight_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains('\0') && name != "." && name != ".."
}

fn read_level(path: &Path) -> Result<Option<u64>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(parse_sysfs_level(&text)),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(IskeleError::Io {
            path: Some(path.to_path_buf()),
            source,
        }),
    }
}

// --- Keyboard ----------------------------------------------------------------

/// Layout list and the current index from `setxkbmap -query`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XkbQuery {
    /// Layout codes, split on commas (`us,tr`).
    pub layouts: Vec<String>,
    /// Variants aligned with [`Self::layouts`] (` ,intl` is an empty first variant).
    pub variants: Vec<String>,
    /// XKB model, usually `pc105`.
    pub model: String,
    /// XKB rules, usually `evdev`.
    pub rules: String,
    /// Comma-separated XKB options.
    pub options: String,
}

impl XkbQuery {
    /// Short tokens such as `us` and `tr(intl)`.
    #[must_use]
    pub fn tokens(&self) -> Vec<String> {
        self.layouts
            .iter()
            .enumerate()
            .map(|(index, layout)| {
                let variant = self.variants.get(index).map_or("", String::as_str);
                layout_token(layout, variant)
            })
            .collect()
    }
}

/// `layout(variant)` when the variant is non-empty.
#[must_use]
pub fn layout_token(layout: &str, variant: &str) -> String {
    if variant.is_empty() {
        layout.to_owned()
    } else {
        format!("{layout}({variant})")
    }
}

/// Parse `setxkbmap -query`. Missing keys become empty lists or strings.
#[must_use]
pub fn parse_setxkbmap_query(text: &str) -> XkbQuery {
    XkbQuery {
        layouts: split_csv(query_field(text, "layout")),
        variants: split_csv(query_field(text, "variant")),
        model: query_field(text, "model").to_owned(),
        rules: query_field(text, "rules").to_owned(),
        options: query_field(text, "options").to_owned(),
    }
}

fn query_field<'a>(text: &'a str, key: &str) -> &'a str {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix(key) else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        return value.trim();
    }
    ""
}

fn split_csv(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value
            .split(',')
            .map(|part| part.trim().to_owned())
            .collect()
    }
}

/// Index of `current` in `tokens`. Exact token, then layout code, else `0`.
#[must_use]
pub fn layout_index(tokens: &[String], current: Option<&str>) -> usize {
    let Some(current) = current.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    if let Some(index) = tokens.iter().position(|token| token == current) {
        return index;
    }
    let current_code = layout_code(current);
    tokens
        .iter()
        .position(|token| layout_code(token) == current_code)
        .unwrap_or(0)
}

fn layout_code(token: &str) -> &str {
    token.split_once('(').map_or(token, |(code, _)| code)
}

/// English name for a layout token. Unknown codes are returned unchanged.
#[must_use]
pub fn layout_display_name(token: &str) -> String {
    let (code, variant) = split_layout_token(token);
    match layout_code_name(code) {
        Some(name) if variant.is_empty() => name.to_owned(),
        Some(name) => format!("{name} ({variant})"),
        None => token.to_owned(),
    }
}

fn split_layout_token(token: &str) -> (&str, &str) {
    let Some((code, rest)) = token.split_once('(') else {
        return (token, "");
    };
    (code, rest.strip_suffix(')').unwrap_or(rest))
}

fn layout_code_name(code: &str) -> Option<&'static str> {
    let index = LAYOUT_NAMES
        .binary_search_by(|(key, _)| (*key).cmp(code))
        .ok()?;
    Some(LAYOUT_NAMES[index].1)
}

/// XKB layout code to a short English name. Sorted by code.
const LAYOUT_NAMES: &[(&str, &str)] = &[
    ("al", "Albanian"),
    ("am", "Armenian"),
    ("ara", "Arabic"),
    ("at", "German (Austria)"),
    ("az", "Azerbaijani"),
    ("ba", "Bosnian"),
    ("be", "Belgian"),
    ("bg", "Bulgarian"),
    ("br", "Portuguese (Brazil)"),
    ("by", "Belarusian"),
    ("ca", "French (Canada)"),
    ("ch", "Switzerland"),
    ("cz", "Czech"),
    ("de", "German"),
    ("dk", "Danish"),
    ("ee", "Estonian"),
    ("es", "Spanish"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("gb", "English (UK)"),
    ("ge", "Georgian"),
    ("gr", "Greek"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("ie", "Irish"),
    ("il", "Hebrew"),
    ("in", "Indian"),
    ("ir", "Persian"),
    ("is", "Icelandic"),
    ("it", "Italian"),
    ("jp", "Japanese"),
    ("kr", "Korean"),
    ("kz", "Kazakh"),
    ("latam", "Spanish (Latin American)"),
    ("lt", "Lithuanian"),
    ("lv", "Latvian"),
    ("mk", "Macedonian"),
    ("nl", "Dutch"),
    ("no", "Norwegian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("rs", "Serbian"),
    ("ru", "Russian"),
    ("se", "Swedish"),
    ("si", "Slovenian"),
    ("sk", "Slovak"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("ua", "Ukrainian"),
    ("us", "English (US)"),
    ("uz", "Uzbek"),
    ("vn", "Vietnamese"),
];

/// How [`plan_layout_switch`] would change the current layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutSwitch {
    /// `xkb-switch -s <token>`.
    XkbSwitch(String),
    /// `xkblayout-state set <index>` with a 0-based index.
    XkbLayoutState(usize),
    /// `setxkbmap` arguments that rotate `index` to the front of the list.
    Setxkbmap(Vec<String>),
}

/// Pick `xkb-switch`, then `xkblayout-state`, then `setxkbmap`.
pub fn plan_layout_switch(
    programs: &[&str],
    query: &XkbQuery,
    index: usize,
) -> Result<LayoutSwitch> {
    let tokens = query.tokens();
    if tokens.is_empty() {
        return Err(widget_err("keyboard: no layouts"));
    }
    if index >= tokens.len() {
        return Err(widget_err("keyboard: layout index is out of range"));
    }
    if programs.contains(&"xkb-switch") {
        return Ok(LayoutSwitch::XkbSwitch(tokens[index].clone()));
    }
    if programs.contains(&"xkblayout-state") {
        return Ok(LayoutSwitch::XkbLayoutState(index));
    }
    if programs.contains(&"setxkbmap") {
        return Ok(LayoutSwitch::Setxkbmap(setxkbmap_switch_args(query, index)));
    }
    Err(widget_err("keyboard: no layout switch tool"))
}

/// `setxkbmap` arguments that make `index` group 0, preserving model and options.
#[must_use]
pub fn setxkbmap_switch_args(query: &XkbQuery, index: usize) -> Vec<String> {
    let len = query.layouts.len();
    if len == 0 {
        return Vec::new();
    }
    let index = index % len;
    let variants = aligned_variants(&query.variants, len);
    let mut args = vec![
        "-layout".to_owned(),
        rotate(&query.layouts, index).join(","),
        "-variant".to_owned(),
        rotate(&variants, index).join(","),
    ];
    if !query.model.is_empty() {
        args.push("-model".to_owned());
        args.push(query.model.clone());
    }
    if !query.rules.is_empty() {
        args.push("-rules".to_owned());
        args.push(query.rules.clone());
    }
    args.push("-option".to_owned());
    args.push(String::new());
    for option in query
        .options
        .split(',')
        .map(str::trim)
        .filter(|option| !option.is_empty())
    {
        args.push("-option".to_owned());
        args.push(option.to_owned());
    }
    args
}

fn aligned_variants(variants: &[String], len: usize) -> Vec<String> {
    let mut aligned: Vec<String> = variants.iter().take(len).cloned().collect();
    aligned.resize(len, String::new());
    aligned
}

fn rotate(items: &[String], index: usize) -> Vec<String> {
    if items.is_empty() {
        return Vec::new();
    }
    let index = index % items.len();
    items[index..]
        .iter()
        .chain(&items[..index])
        .cloned()
        .collect()
}

/// Layouts currently configured, and which one is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardState {
    /// Short tokens in XKB order.
    pub tokens: Vec<String>,
    /// Index into [`Self::tokens`].
    pub current: usize,
}

/// Read the layout list and switch the active layout.
pub trait KeyboardSource: Send + Sync {
    /// Current layouts. An empty token list means the layout tool is absent.
    fn state(&self) -> Result<KeyboardState>;

    /// Make `index` the active layout.
    fn set_current(&self, index: usize) -> Result<()>;
}

/// `WidgetId::KeyboardLayout` provider.
#[derive(Debug)]
pub struct KeyboardLayoutWidget<K> {
    source: K,
}

impl<K: KeyboardSource> KeyboardLayoutWidget<K> {
    #[must_use]
    pub fn new(source: K) -> Self {
        Self { source }
    }

    /// Snapshot of the current layout and the configured list.
    pub fn snapshot(&self) -> Result<KeyboardLayoutSnapshot> {
        Ok(snapshot_from_keyboard(&self.source.state()?))
    }

    fn advance(&self) -> Result<()> {
        let state = self.source.state()?;
        if state.tokens.is_empty() {
            return Err(widget_err("keyboard: no layouts"));
        }
        let len = state.tokens.len();
        let current = state.current % len;
        let next = (current + 1) % len;
        if next == current {
            return Ok(());
        }
        self.source.set_current(next)
    }
}

impl<K: KeyboardSource> WidgetProvider for KeyboardLayoutWidget<K> {
    fn id(&self) -> WidgetId {
        WidgetId::KeyboardLayout
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        Ok(WidgetSnapshot::KeyboardLayout(self.snapshot()?))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        match action {
            WidgetAction::NextKeyboardLayout => self.advance(),
            _ => Err(widget_err("keyboard does not handle this action")),
        }
    }
}

fn snapshot_from_keyboard(state: &KeyboardState) -> KeyboardLayoutSnapshot {
    if state.tokens.is_empty() {
        return KeyboardLayoutSnapshot {
            current_short: String::new(),
            current_name: String::new(),
            layouts: Vec::new(),
        };
    }
    let current = &state.tokens[state.current % state.tokens.len()];
    KeyboardLayoutSnapshot {
        current_short: current.clone(),
        current_name: layout_display_name(current),
        layouts: state.tokens.clone(),
    }
}

/// Production XKB source. The layout list comes from `setxkbmap -query`.
/// The current token comes from `xkb-switch -p`, then `xkblayout-state print %s`.
/// Switching prefers those tools and falls back to rotating the `setxkbmap` list.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemKeyboard;

impl SystemKeyboard {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl KeyboardSource for SystemKeyboard {
    fn state(&self) -> Result<KeyboardState> {
        if !program_on_path("setxkbmap") {
            return Ok(KeyboardState {
                tokens: Vec::new(),
                current: 0,
            });
        }
        let text = run_text("setxkbmap", &["-query".to_owned()])?;
        let tokens = parse_setxkbmap_query(&text).tokens();
        let current = layout_index(&tokens, probe_current_token().as_deref());
        Ok(KeyboardState { tokens, current })
    }

    fn set_current(&self, index: usize) -> Result<()> {
        let query = if program_on_path("setxkbmap") {
            let text = run_text("setxkbmap", &["-query".to_owned()])?;
            parse_setxkbmap_query(&text)
        } else {
            XkbQuery::default()
        };
        let programs = installed(&["xkb-switch", "xkblayout-state", "setxkbmap"]);
        let plan = plan_layout_switch(&programs, &query, index)?;
        match plan {
            LayoutSwitch::XkbSwitch(token) => run_status("xkb-switch", &["-s".to_owned(), token]),
            LayoutSwitch::XkbLayoutState(index) => {
                run_status("xkblayout-state", &["set".to_owned(), index.to_string()])
            }
            LayoutSwitch::Setxkbmap(args) => run_status("setxkbmap", &args),
        }
    }
}

fn probe_current_token() -> Option<String> {
    if program_on_path("xkb-switch") {
        if let Ok(text) = run_text("xkb-switch", &["-p".to_owned()]) {
            let token = text.trim();
            if !token.is_empty() {
                return Some(token.to_owned());
            }
        }
    }
    if program_on_path("xkblayout-state") {
        if let Ok(text) = run_text("xkblayout-state", &["print".to_owned(), "%s".to_owned()]) {
            let token = text.trim();
            if !token.is_empty() {
                return Some(token.to_owned());
            }
        }
    }
    None
}

/// Register the audio, keyboard, and screenshot providers.
pub fn register_hardware_widgets<A, K, E>(
    registry: &mut crate::WidgetRegistry,
    audio: AudioWidget<A>,
    keyboard: KeyboardLayoutWidget<K>,
    screenshot: ScreenshotWidget<E>,
) where
    A: AudioControl + 'static,
    K: KeyboardSource + 'static,
    E: ScreenshotEnvironment + 'static,
{
    registry.register(Box::new(audio));
    registry.register(Box::new(keyboard));
    registry.register(Box::new(screenshot));
}

// --- Process helpers ---------------------------------------------------------

fn installed<'a>(names: &[&'a str]) -> Vec<&'a str> {
    names
        .iter()
        .copied()
        .filter(|name| program_on_path(name))
        .collect()
}

fn program_on_path(name: &str) -> bool {
    if name.is_empty() || name.contains('/') || name.contains('\0') {
        return false;
    }
    let Ok(path) = env::var("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

fn run_text(program: &str, args: &[String]) -> Result<String> {
    let output = command_output(program, args)?;
    if !output.status.success() {
        return Err(widget_err(command_failure(program, &output)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_status(program: &str, args: &[String]) -> Result<()> {
    let output = command_output(program, args)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(widget_err(command_failure(program, &output)))
    }
}

fn command_output(program: &str, args: &[String]) -> Result<std::process::Output> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| IskeleError::Io {
            path: Some(PathBuf::from(program)),
            source,
        })
}

fn command_failure(program: &str, output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        format!("{program} exited with {}", output.status)
    } else {
        format!("{program} exited with {}: {stderr}", output.status)
    }
}

fn widget_err(message: impl Into<String>) -> IskeleError {
    IskeleError::Widget(message.into())
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;
    use crate::WidgetRegistry;
    use crate::screenshot::{ScreenshotEnvironment, ScreenshotWidget};
    use std::sync::{Arc, Mutex};

    const PACTL_LIST: &str = "\
Sink #0
\tState: RUNNING
\tName: alsa_output.pci-0000_00_1f.3.analog-stereo
\tDescription: Built-in Audio Analog Stereo
\tMute: no
\tVolume: front-left: 32768 /  50% / -18.06 dB,   front-right: 65536 / 100% / 0.00 dB
\t        balance 0.00
\tBase Volume: 65536 / 100% / 0.00 dB

Sink #1
\tState: IDLE
\tName: alsa_output.usb-headset
\tDescription: USB Headset
\tMute: yes
\tVolume: front-left: 65536 / 100% / 0.00 dB,   front-right: 65536 / 100% / 0.00 dB,
\t        rear-left: 0 /  0% / -inf dB,   rear-right: 0 /  0% / -inf dB
\tBase Volume: 65536 / 100% / 0.00 dB

Sink Input #4
\tName: should-not-replace-the-sink
\tMute: no
\tVolume: front-left: 65536 / 100% / 0.00 dB
";

    const WPCTL_STATUS: &str = "\
Audio
 ├─ Devices:
 │      42. Built-in Audio                      [alsa]
 │
 ├─ Sinks:
 │  *   48. Built-in Audio Analog Stereo        [vol: 0.40]
 │      49. USB Headset                         [vol: 0.80 MUTED]
 │      60. HDMI Output
 │
 ├─ Sink endpoints:
 │
 ├─ Sources:
 │  *   50. Built-in Audio Analog Stereo        [vol: 1.00]
 │
 └─ Streams:
";

    #[test]
    fn pactl_list_averages_channels_and_skips_sink_inputs() {
        let sinks = parse_pactl_sinks(PACTL_LIST, "alsa_output.usb-headset\n");
        assert_eq!(sinks.len(), 2);
        assert_eq!(
            sinks[0].info.id,
            "alsa_output.pci-0000_00_1f.3.analog-stereo"
        );
        assert_eq!(sinks[0].info.description, "Built-in Audio Analog Stereo");
        assert!(!sinks[0].info.is_default);
        assert!(!sinks[0].muted);
        assert_eq!(sinks[0].volume_percent, 75.0);
        assert!(sinks[0].volume_known);

        assert_eq!(sinks[1].info.id, "alsa_output.usb-headset");
        assert!(sinks[1].info.is_default);
        assert!(sinks[1].muted);
        assert_eq!(sinks[1].volume_percent, 50.0);
        assert_eq!(
            parse_default_sink_name("Default Sink: alsa_output.usb-headset\n"),
            "alsa_output.usb-headset"
        );
        assert_eq!(
            parse_default_sink_name("alsa_output.pci-0000_00_1f.3.analog-stereo\n"),
            "alsa_output.pci-0000_00_1f.3.analog-stereo"
        );
    }

    #[test]
    fn wpctl_status_reads_the_sink_section_only() {
        let sinks = parse_wpctl_status(WPCTL_STATUS);
        assert_eq!(sinks.len(), 3);
        assert_eq!(sinks[0].info.id, "48");
        assert!(sinks[0].info.is_default);
        assert_eq!(sinks[0].volume_percent, 40.0);
        assert!(!sinks[0].muted);
        assert_eq!(sinks[1].info.id, "49");
        assert!(!sinks[1].info.is_default);
        assert_eq!(sinks[1].volume_percent, 80.0);
        assert!(sinks[1].muted);
        assert_eq!(sinks[2].info.id, "60");
        assert_eq!(sinks[2].info.description, "HDMI Output");
        assert!(!sinks[2].volume_known);
        assert_eq!(sinks[2].volume_percent, 0.0);

        assert_eq!(
            parse_wpctl_get_volume("Volume: 0.63 [MUTED]\n"),
            Some((63.0, true))
        );
        assert_eq!(
            parse_wpctl_get_volume("Volume: 1.25\n"),
            Some((125.0, false))
        );
        assert_eq!(parse_wpctl_get_volume("Volume: 0.5\n"), Some((50.0, false)));
        assert_eq!(ratio_to_percent("50%"), Some(50.0));
        assert_eq!(ratio_to_percent("0.333"), Some(33.3));
        assert_eq!(ratio_to_percent("0.3335"), Some(33.4));

        let mut sink = sinks[2].clone();
        assert!(apply_wpctl_get_volume(&mut sink, "Volume: 0.63 [MUTED]\n"));
        assert_eq!(sink.volume_percent, 63.0);
        assert!(sink.muted);
        assert!(sink.volume_known);
        assert!(!apply_wpctl_get_volume(&mut sink, "not a volume\n"));
    }

    #[test]
    fn mixer_commands_and_percent_clamping() {
        assert_eq!(select_mixer(&["pactl", "wpctl"]), Some(MixerTool::Wpctl));
        assert_eq!(select_mixer(&["pactl"]), Some(MixerTool::Pactl));
        assert_eq!(select_mixer(&[]), None);

        let volume = MixerCommand::SetVolume {
            id: "48".to_owned(),
            percent: 40,
        };
        assert_eq!(
            wpctl_command(&volume),
            vec!["set-volume", "48", "40%"]
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        );
        let mute = MixerCommand::SetMuted {
            id: "alsa".to_owned(),
            muted: true,
        };
        assert_eq!(
            pactl_command(&mute),
            vec!["set-sink-mute", "alsa", "1"]
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            pactl_command(&MixerCommand::SetDefault {
                id: "alsa".to_owned()
            }),
            vec!["set-default-sink".to_owned(), "alsa".to_owned()]
        );

        assert_eq!(clamp_percent(49.6).expect("round"), 50);
        assert_eq!(clamp_percent(-10.0).expect("low"), 0);
        assert_eq!(clamp_percent(150.0).expect("high"), 100);
        assert_eq!(clamp_percent(0.0).expect("zero"), 0);
        assert!(clamp_percent(f32::NAN).is_err());
        assert!(clamp_percent(f32::INFINITY).is_err());
    }

    #[derive(Clone, Default)]
    struct FakeAudio {
        inner: Arc<Mutex<FakeAudioInner>>,
    }

    #[derive(Default)]
    struct FakeAudioInner {
        sinks: Vec<MixerSink>,
        volumes: Vec<(String, u8)>,
        mutes: Vec<(String, bool)>,
        defaults: Vec<String>,
        fail: bool,
    }

    impl FakeAudio {
        fn with_sinks(sinks: Vec<MixerSink>) -> Self {
            Self {
                inner: Arc::new(Mutex::new(FakeAudioInner {
                    sinks,
                    ..FakeAudioInner::default()
                })),
            }
        }

        fn volumes(&self) -> Vec<(String, u8)> {
            self.inner.lock().expect("audio").volumes.clone()
        }
    }

    impl AudioControl for FakeAudio {
        fn sinks(&self) -> Result<Vec<MixerSink>> {
            let guard = self.inner.lock().expect("audio");
            if guard.fail {
                return Err(widget_err("audio read failed"));
            }
            Ok(guard.sinks.clone())
        }

        fn set_volume(&self, id: &str, percent: u8) -> Result<()> {
            let mut guard = self.inner.lock().expect("audio");
            guard.volumes.push((id.to_owned(), percent));
            if let Some(sink) = guard.sinks.iter_mut().find(|sink| sink.info.id == id) {
                sink.volume_percent = f32::from(percent);
            }
            Ok(())
        }

        fn set_muted(&self, id: &str, muted: bool) -> Result<()> {
            let mut guard = self.inner.lock().expect("audio");
            guard.mutes.push((id.to_owned(), muted));
            if let Some(sink) = guard.sinks.iter_mut().find(|sink| sink.info.id == id) {
                sink.muted = muted;
            }
            Ok(())
        }

        fn set_default(&self, id: &str) -> Result<()> {
            let mut guard = self.inner.lock().expect("audio");
            guard.defaults.push(id.to_owned());
            for sink in &mut guard.sinks {
                sink.info.is_default = sink.info.id == id;
            }
            Ok(())
        }
    }

    fn audio_snapshot(widget: &AudioWidget<FakeAudio>) -> AudioSnapshot {
        widget.snapshot().expect("audio")
    }

    #[test]
    fn audio_widget_uses_the_default_sink_and_applies_actions() {
        let source = FakeAudio::with_sinks(vec![
            MixerSink::new("speakers", "Speakers", 20.0, false, false),
            MixerSink::new("headset", "Headset", 80.0, true, true),
        ]);
        let mut widget = AudioWidget::new(source.clone());
        assert_eq!(widget.id(), WidgetId::Audio);
        assert_eq!(
            audio_snapshot(&widget),
            AudioSnapshot {
                volume_percent: 80.0,
                muted: true,
                sinks: vec![
                    AudioSinkInfo {
                        id: "speakers".to_owned(),
                        description: "Speakers".to_owned(),
                        is_default: false,
                    },
                    AudioSinkInfo {
                        id: "headset".to_owned(),
                        description: "Headset".to_owned(),
                        is_default: true,
                    },
                ],
            }
        );

        widget
            .handle_action(WidgetAction::SetVolumePercent(40.2))
            .expect("volume");
        assert_eq!(source.volumes(), vec![("headset".to_owned(), 40)]);
        assert_eq!(audio_snapshot(&widget).volume_percent, 40.0);

        widget
            .handle_action(WidgetAction::ToggleMute)
            .expect("mute");
        assert!(!audio_snapshot(&widget).muted);

        widget
            .handle_action(WidgetAction::SelectAudioSink("speakers".to_owned()))
            .expect("select");
        let selected = audio_snapshot(&widget);
        assert_eq!(selected.volume_percent, 20.0);
        assert!(!selected.muted);
        assert!(selected.sinks[0].is_default);
        assert!(!selected.sinks[1].is_default);

        let missing = widget.handle_action(WidgetAction::SelectAudioSink("missing".to_owned()));
        assert!(matches!(missing, Err(IskeleError::NotFound(_))));
        assert!(
            widget
                .handle_action(WidgetAction::SetVolumePercent(f32::NAN))
                .is_err()
        );
        assert_eq!(source.volumes().len(), 1);
        assert!(widget.handle_action(WidgetAction::ToggleWifi).is_err());
    }

    #[test]
    fn audio_widget_without_a_default_flag_uses_the_first_sink() {
        let source = FakeAudio::with_sinks(vec![
            MixerSink::new("a", "", 15.0, false, false),
            MixerSink::new("b", "Bee", 90.0, false, false),
        ]);
        let widget = AudioWidget::new(source);
        let snapshot = audio_snapshot(&widget);
        assert_eq!(snapshot.volume_percent, 15.0);
        assert_eq!(snapshot.sinks[0].description, "a");
        assert!(!snapshot.muted);

        let mut empty = AudioWidget::new(FakeAudio::default());
        assert_eq!(
            audio_snapshot(&empty),
            AudioSnapshot {
                volume_percent: 0.0,
                muted: false,
                sinks: Vec::new(),
            }
        );
        assert!(empty.handle_action(WidgetAction::ToggleMute).is_err());
    }

    #[test]
    fn sysfs_tree_prefers_the_panel_and_actual_brightness() {
        let files = [
            ("intel_backlight/brightness", "400\n"),
            ("intel_backlight/actual_brightness", "500\n"),
            ("intel_backlight/max_brightness", "1000\n"),
            ("acpi_video0/brightness", "10\n"),
            ("acpi_video0/max_brightness", "100\n"),
            ("asus::kbd_backlight/brightness", "2\n"),
            ("asus::kbd_backlight/max_brightness", "3\n"),
            ("broken/brightness", "1\n"),
        ];
        let nodes = backlights_from_sysfs_tree(&files);
        let index = select_backlight(&nodes).expect("panel");
        assert_eq!(nodes[index].name, "intel_backlight");
        assert_eq!(nodes[index].current, 500);
        assert_eq!(levels_to_percent(500, 1000), Some(50.0));

        let panels = nodes
            .iter()
            .filter(|node| node.name != "intel_backlight")
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            panels[select_backlight(&panels).expect("acpi")].name,
            "acpi_video0"
        );

        let keyboards = nodes
            .iter()
            .filter(|node| is_keyboard_backlight(&node.name))
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            keyboards[select_backlight(&keyboards).expect("kbd")].name,
            "asus::kbd_backlight"
        );
        assert!(is_keyboard_backlight("tpacpi::kbd_backlight"));
        assert!(!is_keyboard_backlight("intel_backlight"));
        assert_eq!(parse_sysfs_level("500\n"), Some(500));
        assert_eq!(parse_sysfs_level("nope"), None);
        assert_eq!(percent_to_level(25.0, 1000).expect("level"), 250);
        assert_eq!(percent_to_level(1.0, 1000).expect("level"), 10);
        assert!(levels_to_percent(1, 0).is_none());
    }

    #[test]
    fn ddcutil_text_parses_verbose_and_brief_output() {
        let verbose = "\
VCP code 0x10 (Brightness                    ): current value =    42, max value =   100
";
        assert_eq!(parse_ddcutil_brightness(verbose), Some((42, 100)));
        assert_eq!(
            parse_ddcutil_brightness("VCP 10 C 42 100\n"),
            Some((42, 100))
        );
        assert_eq!(parse_ddcutil_brightness("no monitor\n"), None);
        assert_eq!(
            parse_ddcutil_brightness("current value = 5, max value = 0\n"),
            None
        );
        assert_eq!(levels_to_percent(42, 100), Some(42.0));
    }

    #[derive(Clone, Default)]
    struct FakeBrightness {
        inner: Arc<Mutex<FakeBrightnessInner>>,
    }

    #[derive(Default)]
    struct FakeBrightnessInner {
        nodes: Vec<BacklightNode>,
        ddc: Option<(u64, u64)>,
        writes: Vec<(String, u64)>,
        ddc_sets: Vec<u64>,
    }

    impl FakeBrightness {
        fn sysfs(nodes: Vec<BacklightNode>) -> Self {
            Self {
                inner: Arc::new(Mutex::new(FakeBrightnessInner {
                    nodes,
                    ..FakeBrightnessInner::default()
                })),
            }
        }

        fn writes(&self) -> Vec<(String, u64)> {
            self.inner.lock().expect("brightness").writes.clone()
        }

        fn ddc_sets(&self) -> Vec<u64> {
            self.inner.lock().expect("brightness").ddc_sets.clone()
        }
    }

    impl BrightnessSource for FakeBrightness {
        fn backlights(&self) -> Result<Vec<BacklightNode>> {
            Ok(self.inner.lock().expect("brightness").nodes.clone())
        }

        fn write_backlight(&self, name: &str, level: u64) -> Result<()> {
            self.inner
                .lock()
                .expect("brightness")
                .writes
                .push((name.to_owned(), level));
            Ok(())
        }

        fn ddcutil_brightness(&self) -> Result<Option<(u64, u64)>> {
            Ok(self.inner.lock().expect("brightness").ddc)
        }

        fn set_ddcutil_brightness(&self, value: u64) -> Result<()> {
            self.inner.lock().expect("brightness").ddc_sets.push(value);
            Ok(())
        }
    }

    #[test]
    fn brightness_helper_fills_quick_settings_and_writes_sysfs() {
        let source = FakeBrightness::sysfs(vec![
            BacklightNode {
                name: "acpi_video0".to_owned(),
                current: 10,
                max: 100,
            },
            BacklightNode {
                name: "intel_backlight".to_owned(),
                current: 500,
                max: 1000,
            },
        ]);
        let helper = BrightnessHelper::new(source.clone());
        assert_eq!(helper.percent().expect("percent"), Some(50.0));

        let mut quick = QuickSettingsSnapshot {
            wifi_enabled: true,
            wifi_ssid: Some("cafe".to_owned()),
            bluetooth_enabled: false,
            brightness_percent: None,
            dnd_enabled: true,
        };
        fill_quick_settings_brightness(&mut quick, &source).expect("fill");
        assert_eq!(quick.brightness_percent, Some(50.0));
        assert!(quick.wifi_enabled);
        assert_eq!(quick.wifi_ssid.as_deref(), Some("cafe"));
        assert!(quick.dnd_enabled);

        assert!(
            helper
                .apply_action(&WidgetAction::SetBrightnessPercent(25.0))
                .expect("handled")
        );
        assert_eq!(source.writes(), vec![("intel_backlight".to_owned(), 250)]);
        assert_eq!(source.ddc_sets(), Vec::<u64>::new());
        assert!(
            !helper
                .apply_action(&WidgetAction::ToggleWifi)
                .expect("ignored")
        );
    }

    #[test]
    fn brightness_helper_falls_back_to_ddcutil_and_errors_without_a_device() {
        let source = FakeBrightness {
            inner: Arc::new(Mutex::new(FakeBrightnessInner {
                ddc: Some((42, 100)),
                ..FakeBrightnessInner::default()
            })),
        };
        let helper = BrightnessHelper::new(source.clone());
        assert_eq!(helper.percent().expect("ddc"), Some(42.0));
        helper.set_percent(40.0).expect("set");
        assert_eq!(source.ddc_sets(), vec![40]);
        assert_eq!(source.writes(), Vec::<(String, u64)>::new());

        let missing = BrightnessHelper::new(FakeBrightness::default());
        assert_eq!(missing.percent().expect("none"), None);
        assert!(missing.set_percent(10.0).is_err());
    }

    #[test]
    fn level_to_percent_u32_rounds_clamps_and_rejects_zero_max() {
        assert_eq!(level_to_percent_u32(0, 100), Some(0));
        assert_eq!(level_to_percent_u32(500, 1000), Some(50));
        assert_eq!(level_to_percent_u32(60691, 96000), Some(63));
        assert_eq!(level_to_percent_u32(2, 3), Some(67));
        assert_eq!(level_to_percent_u32(150, 100), Some(100));
        assert_eq!(level_to_percent_u32(50, 0), None);
    }

    #[test]
    fn write_backlight_chain_prefers_sysfs_and_walks_fallbacks() {
        let called = Arc::new(Mutex::new(Vec::<&str>::new()));
        let rec = |label: &'static str, ok: bool, log: Arc<Mutex<Vec<&'static str>>>| {
            move || {
                log.lock().expect("log").push(label);
                if ok {
                    Ok(())
                } else {
                    Err(widget_err(format!("{label} denied")))
                }
            }
        };

        // 1. sysfs succeeds -> no fallbacks called.
        write_backlight_chain(
            rec("sysfs", true, Arc::clone(&called)),
            rec("logind", true, Arc::clone(&called)),
            rec("cinnamon", true, Arc::clone(&called)),
            rec("bctl", true, Arc::clone(&called)),
        )
        .expect("sysfs ok");
        assert_eq!(*called.lock().expect("log"), vec!["sysfs"]);

        // 2. sysfs fails -> logind succeeds.
        called.lock().expect("log").clear();
        write_backlight_chain(
            rec("sysfs", false, Arc::clone(&called)),
            rec("logind", true, Arc::clone(&called)),
            rec("cinnamon", true, Arc::clone(&called)),
            rec("bctl", true, Arc::clone(&called)),
        )
        .expect("logind ok");
        assert_eq!(*called.lock().expect("log"), vec!["sysfs", "logind"]);

        // 3. sysfs + logind fail -> cinnamon succeeds.
        called.lock().expect("log").clear();
        write_backlight_chain(
            rec("sysfs", false, Arc::clone(&called)),
            rec("logind", false, Arc::clone(&called)),
            rec("cinnamon", true, Arc::clone(&called)),
            rec("bctl", true, Arc::clone(&called)),
        )
        .expect("cinnamon ok");
        assert_eq!(
            *called.lock().expect("log"),
            vec!["sysfs", "logind", "cinnamon"]
        );

        // 4. sysfs + logind + cinnamon fail -> brightnessctl succeeds.
        called.lock().expect("log").clear();
        write_backlight_chain(
            rec("sysfs", false, Arc::clone(&called)),
            rec("logind", false, Arc::clone(&called)),
            rec("cinnamon", false, Arc::clone(&called)),
            rec("bctl", true, Arc::clone(&called)),
        )
        .expect("bctl ok");
        assert_eq!(
            *called.lock().expect("log"),
            vec!["sysfs", "logind", "cinnamon", "bctl"]
        );

        // 5. all fail -> combined error mentions every backend.
        called.lock().expect("log").clear();
        let err = write_backlight_chain(
            rec("sysfs", false, Arc::clone(&called)),
            rec("logind", false, Arc::clone(&called)),
            rec("cinnamon", false, Arc::clone(&called)),
            rec("bctl", false, Arc::clone(&called)),
        )
        .expect_err("all fail");
        let msg = err.to_string();
        assert!(msg.contains("sysfs denied"));
        assert!(msg.contains("logind denied"));
        assert!(msg.contains("cinnamon denied"));
        assert!(msg.contains("bctl denied"));
    }

    const SETXKBMAP_QUERY: &str = "\
rules:      evdev
model:      pc105
layout:     us,tr
variant:    ,intl
options:    grp:alt_shift_toggle
";

    #[test]
    fn setxkbmap_query_builds_tokens_names_and_switch_plans() {
        let query = parse_setxkbmap_query(SETXKBMAP_QUERY);
        assert_eq!(query.tokens(), vec!["us".to_owned(), "tr(intl)".to_owned()]);
        assert_eq!(layout_index(&query.tokens(), Some("tr(intl)")), 1);
        assert_eq!(layout_index(&query.tokens(), Some("tr")), 1);
        assert_eq!(layout_index(&query.tokens(), Some("de")), 0);
        assert_eq!(layout_index(&query.tokens(), None), 0);
        assert_eq!(layout_display_name("us"), "English (US)");
        assert_eq!(layout_display_name("tr"), "Turkish");
        assert_eq!(layout_display_name("us(intl)"), "English (US) (intl)");
        assert_eq!(layout_display_name("zz"), "zz");

        for pair in LAYOUT_NAMES.windows(2) {
            assert!(pair[0].0 < pair[1].0, "{} then {}", pair[0].0, pair[1].0);
        }

        assert_eq!(
            plan_layout_switch(&["setxkbmap", "xkb-switch"], &query, 1).expect("plan"),
            LayoutSwitch::XkbSwitch("tr(intl)".to_owned())
        );
        assert_eq!(
            plan_layout_switch(&["xkblayout-state"], &query, 1).expect("plan"),
            LayoutSwitch::XkbLayoutState(1)
        );
        assert_eq!(
            plan_layout_switch(&["setxkbmap"], &query, 1).expect("plan"),
            LayoutSwitch::Setxkbmap(vec![
                "-layout".to_owned(),
                "tr,us".to_owned(),
                "-variant".to_owned(),
                "intl,".to_owned(),
                "-model".to_owned(),
                "pc105".to_owned(),
                "-rules".to_owned(),
                "evdev".to_owned(),
                "-option".to_owned(),
                String::new(),
                "-option".to_owned(),
                "grp:alt_shift_toggle".to_owned(),
            ])
        );
        assert!(plan_layout_switch(&[], &query, 0).is_err());
        assert!(plan_layout_switch(&["setxkbmap"], &XkbQuery::default(), 0).is_err());
    }

    #[derive(Clone)]
    struct FakeKeyboard {
        inner: Arc<Mutex<FakeKeyboardInner>>,
    }

    struct FakeKeyboardInner {
        tokens: Vec<String>,
        current: usize,
        sets: Vec<usize>,
    }

    impl FakeKeyboard {
        fn new(tokens: &[&str], current: usize) -> Self {
            Self {
                inner: Arc::new(Mutex::new(FakeKeyboardInner {
                    tokens: tokens.iter().map(|token| (*token).to_owned()).collect(),
                    current,
                    sets: Vec::new(),
                })),
            }
        }

        fn sets(&self) -> Vec<usize> {
            self.inner.lock().expect("keyboard").sets.clone()
        }
    }

    impl KeyboardSource for FakeKeyboard {
        fn state(&self) -> Result<KeyboardState> {
            let guard = self.inner.lock().expect("keyboard");
            Ok(KeyboardState {
                tokens: guard.tokens.clone(),
                current: guard.current,
            })
        }

        fn set_current(&self, index: usize) -> Result<()> {
            let mut guard = self.inner.lock().expect("keyboard");
            guard.sets.push(index);
            guard.current = index;
            Ok(())
        }
    }

    fn keyboard_snapshot(widget: &KeyboardLayoutWidget<FakeKeyboard>) -> KeyboardLayoutSnapshot {
        widget.snapshot().expect("keyboard")
    }

    #[test]
    fn keyboard_widget_cycles_layouts_and_wraps() {
        let source = FakeKeyboard::new(&["us", "tr(intl)", "ru"], 0);
        let mut widget = KeyboardLayoutWidget::new(source.clone());
        assert_eq!(widget.id(), WidgetId::KeyboardLayout);
        assert_eq!(
            keyboard_snapshot(&widget),
            KeyboardLayoutSnapshot {
                current_short: "us".to_owned(),
                current_name: "English (US)".to_owned(),
                layouts: vec!["us".to_owned(), "tr(intl)".to_owned(), "ru".to_owned()],
            }
        );
        widget
            .handle_action(WidgetAction::NextKeyboardLayout)
            .expect("next");
        assert_eq!(keyboard_snapshot(&widget).current_short, "tr(intl)");
        assert_eq!(keyboard_snapshot(&widget).current_name, "Turkish (intl)");
        widget
            .handle_action(WidgetAction::NextKeyboardLayout)
            .expect("next");
        widget
            .handle_action(WidgetAction::NextKeyboardLayout)
            .expect("wrap");
        assert_eq!(keyboard_snapshot(&widget).current_short, "us");
        assert_eq!(source.sets(), vec![1, 2, 0]);
        assert!(widget.handle_action(WidgetAction::ToggleMute).is_err());
    }

    #[test]
    fn a_single_layout_does_not_switch_and_an_empty_list_errors() {
        let single = FakeKeyboard::new(&["tr"], 0);
        let mut widget = KeyboardLayoutWidget::new(single.clone());
        widget
            .handle_action(WidgetAction::NextKeyboardLayout)
            .expect("noop");
        assert_eq!(single.sets(), Vec::<usize>::new());
        assert_eq!(keyboard_snapshot(&widget).current_name, "Turkish");

        let mut empty = KeyboardLayoutWidget::new(FakeKeyboard::new(&[], 0));
        assert_eq!(keyboard_snapshot(&empty).layouts, Vec::<String>::new());
        assert!(
            empty
                .handle_action(WidgetAction::NextKeyboardLayout)
                .is_err()
        );
    }

    #[derive(Clone)]
    struct FakeShot {
        programs: Vec<String>,
    }

    impl ScreenshotEnvironment for FakeShot {
        fn programs(&self) -> Result<Vec<String>> {
            Ok(self.programs.clone())
        }

        fn output_dir(&self) -> Result<PathBuf> {
            Ok(PathBuf::from("/tmp/iskele-test-shots"))
        }

        fn timestamp(&self) -> String {
            "20261216-212500".to_owned()
        }

        fn active_window_id(&self) -> Option<String> {
            None
        }

        fn prepare_dir(&self, _dir: &Path) -> Result<()> {
            Ok(())
        }

        fn run(&self, _program: &str, _args: &[String]) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn register_hardware_widgets_exposes_the_three_providers() {
        let mut registry = WidgetRegistry::new();
        register_hardware_widgets(
            &mut registry,
            AudioWidget::new(FakeAudio::with_sinks(vec![MixerSink::new(
                "speakers", "Speakers", 30.0, false, true,
            )])),
            KeyboardLayoutWidget::new(FakeKeyboard::new(&["us"], 0)),
            ScreenshotWidget::new(FakeShot {
                programs: vec!["gnome-screenshot".to_owned()],
            }),
        );
        let ids = registry.registered_ids();
        assert!(ids.contains(&WidgetId::Audio));
        assert!(ids.contains(&WidgetId::KeyboardLayout));
        assert!(ids.contains(&WidgetId::Screenshot));
        assert_eq!(ids.len(), 3);

        let audio = registry.poll(WidgetId::Audio).expect("audio");
        assert!(matches!(audio, WidgetSnapshot::Audio(_)));
        registry
            .dispatch(WidgetId::Audio, WidgetAction::SetVolumePercent(10.0))
            .expect("dispatch");
        let keyboard = registry.poll(WidgetId::KeyboardLayout).expect("keyboard");
        assert!(matches!(keyboard, WidgetSnapshot::KeyboardLayout(_)));
        let screenshot = registry.poll(WidgetId::Screenshot).expect("screenshot");
        match screenshot {
            WidgetSnapshot::Screenshot(snapshot) => {
                assert_eq!(snapshot.available_backend, "gnome-screenshot");
            }
            _ => panic!("screenshot snapshot"),
        }
    }
}
