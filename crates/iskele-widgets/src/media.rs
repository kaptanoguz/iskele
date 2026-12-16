//! MPRIS2 media backend.
//!
//! [`MediaWidget`] reads `org.mpris.MediaPlayer2.*` players on the session bus,
//! caches album art on disk, and publishes compact waveform bars. Polling stays
//! quiet when D-Bus or a player is missing: the snapshot is stopped instead of
//! an error.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use iskele_core::{
    IskeleError, MediaPlaybackStatus, MediaSnapshot, Result, WidgetAction, WidgetId,
    WidgetProvider, WidgetSnapshot,
};
use zbus::proxy::CacheProperties;
use zbus::{Connection, OwnedVariant};

const MPRIS_NAME_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const KEY_TITLE: &str = "xesam:title";
const KEY_ARTIST: &str = "xesam:artist";
const KEY_ALBUM: &str = "xesam:album";
const KEY_ART_URL: &str = "mpris:artUrl";
const KEY_LENGTH: &str = "mpris:length";
/// Bars in the dock's compact media visualization.
const COMPACT_WAVEFORM_BARS: usize = 16;
const MAX_ART_BYTES: usize = 8 * 1024 * 1024;
const METHOD_TIMEOUT: Duration = Duration::from_millis(750);
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

type MetadataMap = HashMap<String, OwnedVariant>;
type BusResult<T> = std::result::Result<T, BusError>;
type ArtResult<T> = std::result::Result<T, ArtError>;

#[derive(Debug)]
enum BusError {
    NoPlayer,
    Failed(String),
}

impl std::fmt::Display for BusError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPlayer => formatter.write_str("no active media player"),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ArtError {
    BadUrl,
    UnsupportedHost,
    UnsupportedScheme,
    #[cfg(test)]
    Missing,
    Empty,
    TooLarge,
    Io(String),
}

impl std::fmt::Display for ArtError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadUrl => formatter.write_str("invalid artwork URL"),
            Self::UnsupportedHost => formatter.write_str("artwork file URL host is not local"),
            Self::UnsupportedScheme => formatter.write_str("unsupported artwork URL"),
            #[cfg(test)]
            Self::Missing => formatter.write_str("artwork bytes are unavailable"),
            Self::Empty => formatter.write_str("artwork is empty"),
            Self::TooLarge => formatter.write_str("artwork exceeds the cache limit"),
            Self::Io(message) => formatter.write_str(message),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PlayerState {
    bus_name: String,
    identity: String,
    status: MediaPlaybackStatus,
    title: String,
    artist: String,
    album: String,
    art_url: Option<String>,
    position_us: i64,
    duration_us: i64,
    samples: Vec<f32>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedMeta {
    title: String,
    artist: String,
    album: String,
    art_url: Option<String>,
    duration_us: i64,
}

#[derive(Clone, Copy)]
enum Transport {
    PlayPause,
    Next,
    Previous,
    Seek(i64),
}

fn parse_playback_status(raw: &str) -> MediaPlaybackStatus {
    match raw.trim() {
        "Playing" => MediaPlaybackStatus::Playing,
        "Paused" => MediaPlaybackStatus::Paused,
        _ => MediaPlaybackStatus::Stopped,
    }
}

fn is_mpris_player(name: &str) -> bool {
    name.len() > MPRIS_NAME_PREFIX.len() && name.starts_with(MPRIS_NAME_PREFIX)
}

fn parse_metadata_map(fields: &MetadataMap) -> ParsedMeta {
    let title = fields.get(KEY_TITLE).map_or(String::new(), variant_text);
    let artist = fields
        .get(KEY_ARTIST)
        .map(variant_artists)
        .unwrap_or_default();
    let album = fields.get(KEY_ALBUM).map_or(String::new(), variant_text);
    let art_url = fields.get(KEY_ART_URL).and_then(variant_art_url);
    let duration_us = fields
        .get(KEY_LENGTH)
        .and_then(variant_micros)
        .unwrap_or(0)
        .max(0);
    ParsedMeta {
        title,
        artist,
        album,
        art_url,
        duration_us,
    }
}

fn variant_text(value: &OwnedVariant) -> String {
    variant_str(value).unwrap_or_default()
}

fn variant_art_url(value: &OwnedVariant) -> Option<String> {
    let text = variant_str(value)?;
    if text.is_empty() { None } else { Some(text) }
}

fn variant_artists(value: &OwnedVariant) -> String {
    if let Some(text) = variant_str(value) {
        return text;
    }
    let Ok(array) = <&zbus::Array>::try_from(value) else {
        return String::new();
    };
    array
        .inner()
        .iter()
        .filter_map(variant_str_ref)
        .collect::<Vec<_>>()
        .join(", ")
}

fn variant_str(value: &OwnedVariant) -> Option<String> {
    let text = <&str>::try_from(value).ok()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

fn variant_str_ref(value: &zbus::Variant<'_>) -> Option<String> {
    let text = value.downcast_ref::<&str>().ok()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

fn variant_micros(value: &OwnedVariant) -> Option<i64> {
    if let Ok(micros) = i64::try_from(value) {
        return Some(micros);
    }
    if let Ok(micros) = u64::try_from(value) {
        return Some(i64::try_from(micros).unwrap_or(i64::MAX));
    }
    if let Ok(micros) = i32::try_from(value) {
        return Some(i64::from(micros));
    }
    if let Ok(micros) = u32::try_from(value) {
        return Some(i64::from(micros));
    }
    None
}

fn display_name(identity: &str, bus_name: &str) -> String {
    let trimmed = identity.trim();
    if trimmed.is_empty() {
        bus_name
            .strip_prefix(MPRIS_NAME_PREFIX)
            .unwrap_or(bus_name)
            .to_owned()
    } else {
        trimmed.to_owned()
    }
}

const fn us_to_secs(microseconds: i64) -> u64 {
    if microseconds <= 0 {
        0
    } else {
        (microseconds as u64) / 1_000_000
    }
}

const fn secs_to_offset_us(secs: i64) -> i64 {
    secs.saturating_mul(1_000_000)
}

fn clamped_position_us(position_us: i64, duration_us: i64) -> i64 {
    let position_us = position_us.max(0);
    if duration_us > 0 {
        position_us.min(duration_us)
    } else {
        position_us
    }
}

fn playback_seconds(position_us: i64, duration_us: i64) -> (u64, u64) {
    let duration_us = duration_us.max(0);
    let position_us = clamped_position_us(position_us, duration_us);
    (us_to_secs(position_us), us_to_secs(duration_us))
}

/// Peak-bucket `samples` into `bar_count` bars scaled to `0.0..=1.0`.
///
/// Each finite sample contributes its absolute value. Sample `i` falls in bar
/// `i * bar_count / samples.len()`, and the bar keeps the peak in that bucket.
/// The loudest bar becomes `1.0`. Silence, non-finite samples, and an empty
/// input stay at `0.0`. `bar_count == 0` returns an empty vector.
fn normalize_waveform_bars(samples: &[f32], bar_count: usize) -> Vec<f32> {
    if bar_count == 0 {
        return Vec::new();
    }
    let mut bars = vec![0.0; bar_count];
    if samples.is_empty() {
        return bars;
    }
    let len = samples.len();
    for (index, sample) in samples.iter().enumerate() {
        let magnitude = sample.abs();
        if !magnitude.is_finite() {
            continue;
        }
        let bar_index = usize::try_from(
            u128::try_from(index).unwrap_or(0) * u128::try_from(bar_count).unwrap_or(0)
                / u128::try_from(len).unwrap_or(1),
        )
        .unwrap_or(0);
        if magnitude > bars[bar_index] {
            bars[bar_index] = magnitude;
        }
    }
    let peak = bars.iter().copied().fold(0.0_f32, f32::max);
    if peak > 0.0 {
        for bar in &mut bars {
            *bar = (*bar / peak).clamp(0.0, 1.0);
        }
    }
    bars
}

fn select_player<'a>(
    players: &'a [PlayerState],
    preferred: Option<&str>,
) -> Option<&'a PlayerState> {
    if let Some(name) = preferred {
        if let Some(player) = players
            .iter()
            .find(|player| player.status == MediaPlaybackStatus::Playing && player.bus_name == name)
        {
            return Some(player);
        }
    }
    if let Some(player) = players
        .iter()
        .filter(|player| player.status == MediaPlaybackStatus::Playing)
        .min_by(|left, right| left.bus_name.cmp(&right.bus_name))
    {
        return Some(player);
    }
    if let Some(name) = preferred {
        if let Some(player) = players.iter().find(|player| player.bus_name == name) {
            return Some(player);
        }
    }
    players
        .iter()
        .filter(|player| player.status == MediaPlaybackStatus::Paused)
        .min_by(|left, right| left.bus_name.cmp(&right.bus_name))
        .or_else(|| {
            players
                .iter()
                .min_by(|left, right| left.bus_name.cmp(&right.bus_name))
        })
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn art_extension(bytes: &[u8], url: &str) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ".jpg"
    } else if bytes.starts_with(b"\x89PNG") {
        ".png"
    } else if bytes.starts_with(b"GIF8") {
        ".gif"
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        ".webp"
    } else {
        extension_from_url(url)
    }
}

fn extension_from_url(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let Some((_, extension)) = path.rsplit_once('.') else {
        return ".img";
    };
    if extension.contains('/') {
        return ".img";
    }
    match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => ".jpg",
        "png" => ".png",
        "gif" => ".gif",
        "webp" => ".webp",
        "bmp" => ".bmp",
        _ => ".img",
    }
}

fn cache_artwork(
    dir: &Path,
    url: &str,
    remote: &mut dyn ArtLoader,
    max_bytes: usize,
) -> ArtResult<PathBuf> {
    let hash = format!("{:016x}", fnv1a64(url.as_bytes()));
    if let Some(path) = find_cached(dir, &hash) {
        return Ok(path);
    }
    let bytes = load_art_bytes(url, remote)?;
    if bytes.is_empty() {
        return Err(ArtError::Empty);
    }
    if bytes.len() > max_bytes {
        return Err(ArtError::TooLarge);
    }
    let extension = art_extension(&bytes, url);
    write_cached(dir, &hash, extension, &bytes)
}

fn find_cached(dir: &Path, hash: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Some((stem, _)) = name.split_once('.') else {
            continue;
        };
        if stem != hash {
            continue;
        }
        let path = entry.path();
        let length = std::fs::metadata(&path).ok()?.len();
        if path.is_file() && length > 0 {
            return Some(path);
        }
    }
    None
}

fn write_cached(dir: &Path, hash: &str, extension: &str, bytes: &[u8]) -> ArtResult<PathBuf> {
    std::fs::create_dir_all(dir).map_err(|err| ArtError::Io(err.to_string()))?;
    let destination = dir.join(format!("{hash}{extension}"));
    let temporary = dir.join(format!(".{hash}.partial"));
    std::fs::write(&temporary, bytes).map_err(|err| ArtError::Io(err.to_string()))?;
    if let Err(err) = std::fs::rename(&temporary, &destination) {
        let _ = std::fs::remove_file(&temporary);
        return Err(ArtError::Io(err.to_string()));
    }
    Ok(destination)
}

fn load_art_bytes(url: &str, remote: &mut dyn ArtLoader) -> ArtResult<Vec<u8>> {
    let Some((scheme, rest)) = split_scheme(url) else {
        return Err(ArtError::BadUrl);
    };
    if scheme.eq_ignore_ascii_case("file") {
        return read_file_url(rest);
    }
    if scheme.eq_ignore_ascii_case("data") {
        return decode_data_url(rest);
    }
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        return remote.load(url);
    }
    Err(ArtError::UnsupportedScheme)
}

fn split_scheme(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once(':')?;
    if scheme.is_empty() || !scheme.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return None;
    }
    Some((scheme, rest))
}

fn read_file_url(rest: &str) -> ArtResult<Vec<u8>> {
    let path = file_url_to_path(rest)?;
    std::fs::read(&path).map_err(|err| ArtError::Io(err.to_string()))
}

fn file_url_to_path(rest: &str) -> ArtResult<PathBuf> {
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (host, path) = if let Some(after_slashes) = rest.strip_prefix("//") {
        let (host, path) = after_slashes.split_once('/').ok_or(ArtError::BadUrl)?;
        (host, format!("/{path}"))
    } else if rest.starts_with('/') {
        ("", rest.to_owned())
    } else {
        return Err(ArtError::BadUrl);
    };
    if !host_is_local(host) {
        return Err(ArtError::UnsupportedHost);
    }
    let decoded = percent_decode(&path)?;
    if decoded.is_empty() || decoded.as_bytes().contains(&0) {
        return Err(ArtError::BadUrl);
    }
    Ok(PathBuf::from(decoded))
}

fn host_is_local(host: &str) -> bool {
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "[::1]"
}

fn percent_decode(input: &str) -> ArtResult<String> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(ArtError::BadUrl);
            }
            let high = hex_value(bytes[index + 1]).ok_or(ArtError::BadUrl)?;
            let low = hex_value(bytes[index + 2]).ok_or(ArtError::BadUrl)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| ArtError::BadUrl)
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_data_url(rest: &str) -> ArtResult<Vec<u8>> {
    let (meta, data) = rest.split_once(',').ok_or(ArtError::BadUrl)?;
    if meta
        .split(';')
        .any(|part| part.eq_ignore_ascii_case("base64"))
    {
        decode_base64(data)
    } else {
        Ok(percent_decode(data)?.into_bytes())
    }
}

fn decode_base64(input: &str) -> ArtResult<Vec<u8>> {
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.len() % 4 != 0 {
        return Err(ArtError::BadUrl);
    }
    let mut decoded = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let mut values = [0_u8; 4];
        let mut pads = 0_u8;
        for (index, byte) in chunk.iter().copied().enumerate() {
            if byte == b'=' {
                if index < 2 {
                    return Err(ArtError::BadUrl);
                }
                pads += 1;
                continue;
            }
            if pads > 0 {
                return Err(ArtError::BadUrl);
            }
            values[index] = base64_value(byte).ok_or(ArtError::BadUrl)?;
        }
        let packed = (u32::from(values[0]) << 18)
            | (u32::from(values[1]) << 12)
            | (u32::from(values[2]) << 6)
            | u32::from(values[3]);
        decoded.push((packed >> 16) as u8);
        if pads < 2 {
            decoded.push((packed >> 8) as u8);
        }
        if pads < 1 {
            decoded.push(packed as u8);
        }
    }
    Ok(decoded)
}

const fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn art_cache_dir(xdg_cache_home: Option<&str>, home: Option<&str>, temp: &Path) -> PathBuf {
    if let Some(xdg) = xdg_cache_home
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return PathBuf::from(xdg).join("iskele").join("media");
    }
    if let Some(home) = home.map(str::trim).filter(|value| !value.is_empty()) {
        return PathBuf::from(home)
            .join(".cache")
            .join("iskele")
            .join("media");
    }
    temp.join("iskele").join("media")
}

fn default_art_cache_dir() -> PathBuf {
    let xdg = std::env::var("XDG_CACHE_HOME").ok();
    let home = std::env::var("HOME").ok();
    art_cache_dir(xdg.as_deref(), home.as_deref(), &std::env::temp_dir())
}

trait ArtLoader: Send + Sync {
    fn load(&mut self, url: &str) -> ArtResult<Vec<u8>>;
}

struct RejectRemoteArt;

impl ArtLoader for RejectRemoteArt {
    fn load(&mut self, _url: &str) -> ArtResult<Vec<u8>> {
        Err(ArtError::UnsupportedScheme)
    }
}

trait MediaBus: Send + Sync {
    fn poll_players(&mut self) -> BusResult<Vec<PlayerState>>;
    fn play_pause(&mut self, bus_name: &str) -> BusResult<()>;
    fn next(&mut self, bus_name: &str) -> BusResult<()>;
    fn previous(&mut self, bus_name: &str) -> BusResult<()>;
    fn seek(&mut self, bus_name: &str, offset_us: i64) -> BusResult<()>;
}

struct IdleMediaBus;

impl MediaBus for IdleMediaBus {
    fn poll_players(&mut self) -> BusResult<Vec<PlayerState>> {
        Ok(Vec::new())
    }

    fn play_pause(&mut self, _bus_name: &str) -> BusResult<()> {
        Err(BusError::NoPlayer)
    }

    fn next(&mut self, _bus_name: &str) -> BusResult<()> {
        Err(BusError::NoPlayer)
    }

    fn previous(&mut self, _bus_name: &str) -> BusResult<()> {
        Err(BusError::NoPlayer)
    }

    fn seek(&mut self, _bus_name: &str, _offset_us: i64) -> BusResult<()> {
        Err(BusError::NoPlayer)
    }
}

struct SessionMediaBus {
    connection: Connection,
}

impl SessionMediaBus {
    fn connect() -> zbus::Result<Self> {
        // Each `block_on` runs one round trip on this thread. The `tokio` feature
        // stays disabled so this uses zbus's built-in runtime.
        let connection = zbus::block_on(
            zbus::connection::Builder::session()
                .method_timeout(METHOD_TIMEOUT)
                .build(),
        )?;
        Ok(Self { connection })
    }

    async fn poll_async(&self) -> zbus::Result<Vec<PlayerState>> {
        let names = player_names(&self.connection).await?;
        let mut players = Vec::with_capacity(names.len());
        for name in names {
            if let Some(player) = read_player(&self.connection, &name).await {
                players.push(player);
            }
        }
        Ok(players)
    }
}

impl MediaBus for SessionMediaBus {
    fn poll_players(&mut self) -> BusResult<Vec<PlayerState>> {
        zbus::block_on(self.poll_async()).map_err(|err| BusError::Failed(err.to_string()))
    }

    fn play_pause(&mut self, bus_name: &str) -> BusResult<()> {
        zbus::block_on(call_empty(&self.connection, bus_name, "PlayPause"))
            .map_err(|err| BusError::Failed(err.to_string()))
    }

    fn next(&mut self, bus_name: &str) -> BusResult<()> {
        zbus::block_on(call_empty(&self.connection, bus_name, "Next"))
            .map_err(|err| BusError::Failed(err.to_string()))
    }

    fn previous(&mut self, bus_name: &str) -> BusResult<()> {
        zbus::block_on(call_empty(&self.connection, bus_name, "Previous"))
            .map_err(|err| BusError::Failed(err.to_string()))
    }

    fn seek(&mut self, bus_name: &str, offset_us: i64) -> BusResult<()> {
        zbus::block_on(call_seek(&self.connection, bus_name, offset_us))
            .map_err(|err| BusError::Failed(err.to_string()))
    }
}

async fn player_names(connection: &Connection) -> zbus::Result<Vec<String>> {
    let dbus = zbus::fdo::DBusProxy::new(connection).await?;
    let names = dbus.list_names().await?;
    let mut players = Vec::new();
    for name in names {
        let text = name.as_str();
        if is_mpris_player(text) {
            players.push(text.to_owned());
        }
    }
    players.sort();
    Ok(players)
}

async fn read_player(connection: &Connection, bus_name: &str) -> Option<PlayerState> {
    let root = proxy_for(connection, bus_name, MPRIS_ROOT_IFACE)
        .await
        .ok()?;
    let player = proxy_for(connection, bus_name, MPRIS_PLAYER_IFACE)
        .await
        .ok()?;
    let status_raw = player.get_property::<String>("PlaybackStatus").await.ok()?;
    let identity = root
        .get_property::<String>("Identity")
        .await
        .unwrap_or_default();
    let metadata = player
        .get_property::<MetadataMap>("Metadata")
        .await
        .unwrap_or_default();
    let position_us = player.get_property::<i64>("Position").await.unwrap_or(0);
    let parsed = parse_metadata_map(&metadata);
    // MPRIS has no spectrum property. A live player contributes silence until a
    // sample source fills `PlayerState::samples`.
    Some(PlayerState {
        bus_name: bus_name.to_owned(),
        identity: display_name(&identity, bus_name),
        status: parse_playback_status(&status_raw),
        title: parsed.title,
        artist: parsed.artist,
        album: parsed.album,
        art_url: parsed.art_url,
        position_us,
        duration_us: parsed.duration_us,
        samples: Vec::new(),
    })
}

async fn proxy_for<'a>(
    connection: &Connection,
    bus_name: &'a str,
    interface: &'a str,
) -> zbus::Result<zbus::Proxy<'a>> {
    zbus::proxy::Builder::<zbus::Proxy<'_>>::new(connection)
        .destination(bus_name)
        .path(MPRIS_PATH)
        .interface(interface)
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

async fn call_empty(connection: &Connection, bus_name: &str, method: &str) -> zbus::Result<()> {
    let proxy = proxy_for(connection, bus_name, MPRIS_PLAYER_IFACE).await?;
    proxy.call::<_, _, ()>(method, &()).await
}

async fn call_seek(connection: &Connection, bus_name: &str, offset_us: i64) -> zbus::Result<()> {
    let proxy = proxy_for(connection, bus_name, MPRIS_PLAYER_IFACE).await?;
    proxy.call::<_, _, ()>("Seek", &(offset_us,)).await
}

/// MPRIS media widget.
///
/// [`Self::system`] connects to `org.mpris.MediaPlayer2.*`. When the session
/// bus is absent, or no player is running, [`WidgetProvider::poll_snapshot`]
/// returns a stopped [`MediaSnapshot`]. Transport actions still fail when no
/// player can receive them.
///
/// Album art from `file:` and `data:` URLs is copied into
/// `$XDG_CACHE_HOME/iskele/media` (or `~/.cache/iskele/media`). `http:` and
/// `https:` art is cached when a loader supplies the bytes. The session widget
/// does not open a socket, and leaves `art_path` empty when those bytes are
/// unavailable.
///
/// Compact `waveform_bars` are peak-normalized into `0.0..=1.0`. MPRIS carries
/// no spectrum, so a live player yields zeros until a sample source provides
/// levels. [`WidgetAction::MediaSeekSecs`] is a relative seek in seconds, the
/// same offset MPRIS `Seek` uses after conversion to microseconds.
#[must_use]
pub struct MediaWidget {
    bus: Box<dyn MediaBus>,
    art: Box<dyn ArtLoader>,
    cache_dir: PathBuf,
    preferred_bus: Option<String>,
}

impl MediaWidget {
    /// Session-bus widget, or a stopped widget when D-Bus cannot be reached.
    pub fn system() -> Self {
        let cache_dir = default_art_cache_dir();
        let bus: Box<dyn MediaBus> = match SessionMediaBus::connect() {
            Ok(bus) => Box::new(bus),
            Err(_) => Box::new(IdleMediaBus),
        };
        Self::from_parts(bus, Box::new(RejectRemoteArt), cache_dir)
    }

    fn from_parts(bus: Box<dyn MediaBus>, art: Box<dyn ArtLoader>, cache_dir: PathBuf) -> Self {
        Self {
            bus,
            art,
            cache_dir,
            preferred_bus: None,
        }
    }

    fn empty_snapshot() -> MediaSnapshot {
        MediaSnapshot {
            player_name: String::new(),
            status: MediaPlaybackStatus::Stopped,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            art_path: None,
            position_secs: 0,
            duration_secs: 0,
            waveform_bars: normalize_waveform_bars(&[], COMPACT_WAVEFORM_BARS),
        }
    }

    fn snapshot_from(player: &PlayerState, art_path: Option<PathBuf>) -> MediaSnapshot {
        let (position_secs, duration_secs) =
            playback_seconds(player.position_us, player.duration_us);
        MediaSnapshot {
            player_name: player.identity.clone(),
            status: player.status,
            title: player.title.clone(),
            artist: player.artist.clone(),
            album: player.album.clone(),
            art_path,
            position_secs,
            duration_secs,
            waveform_bars: normalize_waveform_bars(&player.samples, COMPACT_WAVEFORM_BARS),
        }
    }

    fn cached_art(&mut self, url: Option<&str>) -> Option<PathBuf> {
        let url = url.filter(|value| !value.is_empty())?;
        cache_artwork(&self.cache_dir, url, self.art.as_mut(), MAX_ART_BYTES).ok()
    }

    fn transport(&mut self, transport: Transport) -> Result<()> {
        let players = self
            .bus
            .poll_players()
            .map_err(|err| IskeleError::Widget(err.to_string()))?;
        let bus_name = select_player(&players, self.preferred_bus.as_deref())
            .map(|player| player.bus_name.clone())
            .ok_or_else(|| IskeleError::Widget("no active media player".to_owned()))?;
        let call = match transport {
            Transport::PlayPause => self.bus.play_pause(&bus_name),
            Transport::Next => self.bus.next(&bus_name),
            Transport::Previous => self.bus.previous(&bus_name),
            Transport::Seek(secs) => self.bus.seek(&bus_name, secs_to_offset_us(secs)),
        };
        call.map_err(|err| IskeleError::Widget(err.to_string()))?;
        self.preferred_bus = Some(bus_name);
        Ok(())
    }
}

impl WidgetProvider for MediaWidget {
    fn id(&self) -> WidgetId {
        WidgetId::Media
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let Ok(players) = self.bus.poll_players() else {
            return Ok(WidgetSnapshot::Media(Self::empty_snapshot()));
        };
        let Some(player) = select_player(&players, self.preferred_bus.as_deref()).cloned() else {
            self.preferred_bus = None;
            return Ok(WidgetSnapshot::Media(Self::empty_snapshot()));
        };
        self.preferred_bus = Some(player.bus_name.clone());
        let art_path = self.cached_art(player.art_url.as_deref());
        Ok(WidgetSnapshot::Media(Self::snapshot_from(
            &player, art_path,
        )))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        match action {
            WidgetAction::MediaPlayPause => self.transport(Transport::PlayPause),
            WidgetAction::MediaNext => self.transport(Transport::Next),
            WidgetAction::MediaPrevious => self.transport(Transport::Previous),
            WidgetAction::MediaSeekSecs(secs) => self.transport(Transport::Seek(secs)),
            other => Err(IskeleError::Widget(format!(
                "media widget does not handle {other:?}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    use iskele_core::{
        MediaPlaybackStatus, WidgetAction, WidgetId, WidgetProvider, WidgetSnapshot,
    };

    use super::{
        ArtError, ArtLoader, BusError, BusResult, COMPACT_WAVEFORM_BARS, IdleMediaBus, MediaBus,
        MediaWidget, PlayerState, RejectRemoteArt, art_cache_dir, art_extension, cache_artwork,
        decode_base64, display_name, fnv1a64, is_mpris_player, normalize_waveform_bars,
        parse_metadata_map, parse_playback_status, playback_seconds, secs_to_offset_us,
        select_player,
    };

    type PlayerList = Arc<Mutex<Vec<PlayerState>>>;
    type ActionLog = Arc<Mutex<Vec<String>>>;
    type FailFlag = Arc<std::sync::atomic::AtomicBool>;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            use std::sync::atomic::AtomicU64;
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("iskele-media-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct SharedBus {
        players: Arc<Mutex<Vec<PlayerState>>>,
        fail_poll: Arc<std::sync::atomic::AtomicBool>,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl SharedBus {
        fn new(players: Vec<PlayerState>) -> (Self, PlayerList, ActionLog) {
            let players = Arc::new(Mutex::new(players));
            let log = Arc::new(Mutex::new(Vec::new()));
            let bus = Self {
                players: Arc::clone(&players),
                fail_poll: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                log: Arc::clone(&log),
            };
            (bus, players, log)
        }

        fn player_mut<'a>(
            players: &'a mut [PlayerState],
            bus_name: &str,
        ) -> BusResult<&'a mut PlayerState> {
            players
                .iter_mut()
                .find(|player| player.bus_name == bus_name)
                .ok_or(BusError::NoPlayer)
        }
    }

    impl MediaBus for SharedBus {
        fn poll_players(&mut self) -> super::BusResult<Vec<PlayerState>> {
            if self.fail_poll.load(Ordering::Relaxed) {
                return Err(BusError::Failed("session bus unavailable".to_owned()));
            }
            Ok(self.players.lock().expect("players").clone())
        }

        fn play_pause(&mut self, bus_name: &str) -> super::BusResult<()> {
            {
                let mut players = self.players.lock().expect("players");
                let player = Self::player_mut(&mut players, bus_name)?;
                player.status = match player.status {
                    MediaPlaybackStatus::Playing => MediaPlaybackStatus::Paused,
                    MediaPlaybackStatus::Paused | MediaPlaybackStatus::Stopped => {
                        MediaPlaybackStatus::Playing
                    }
                };
            }
            self.log
                .lock()
                .expect("log")
                .push(format!("play_pause {bus_name}"));
            Ok(())
        }

        fn next(&mut self, bus_name: &str) -> super::BusResult<()> {
            {
                let mut players = self.players.lock().expect("players");
                let player = Self::player_mut(&mut players, bus_name)?;
                player.title = format!("{} #next", player.title);
                player.position_us = 0;
            }
            self.log
                .lock()
                .expect("log")
                .push(format!("next {bus_name}"));
            Ok(())
        }

        fn previous(&mut self, bus_name: &str) -> super::BusResult<()> {
            {
                let mut players = self.players.lock().expect("players");
                let player = Self::player_mut(&mut players, bus_name)?;
                player.title = format!("{} #previous", player.title);
                player.position_us = 0;
            }
            self.log
                .lock()
                .expect("log")
                .push(format!("previous {bus_name}"));
            Ok(())
        }

        fn seek(&mut self, bus_name: &str, offset_us: i64) -> super::BusResult<()> {
            {
                let mut players = self.players.lock().expect("players");
                let player = Self::player_mut(&mut players, bus_name)?;
                let next = player.position_us.saturating_add(offset_us).max(0);
                player.position_us = if player.duration_us > 0 {
                    next.min(player.duration_us)
                } else {
                    next
                };
            }
            self.log
                .lock()
                .expect("log")
                .push(format!("seek {bus_name} {offset_us}"));
            Ok(())
        }
    }

    struct CountingArt {
        bytes: HashMapBytes,
        hits: Arc<AtomicU32>,
    }

    type HashMapBytes = std::collections::HashMap<String, Vec<u8>>;

    impl ArtLoader for CountingArt {
        fn load(&mut self, url: &str) -> super::ArtResult<Vec<u8>> {
            self.hits.fetch_add(1, Ordering::Relaxed);
            self.bytes.get(url).cloned().ok_or(ArtError::Missing)
        }
    }

    fn owned_variant(value: impl Into<zbus::Variant<'static>>) -> zbus::OwnedVariant {
        let variant: zbus::Variant<'static> = value.into();
        variant.try_into_owned().expect("owned variant")
    }

    fn metadata(entries: Vec<(&str, zbus::OwnedVariant)>) -> super::MetadataMap {
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect()
    }

    fn blank_player(bus_name: &str, identity: &str, status: MediaPlaybackStatus) -> PlayerState {
        PlayerState {
            bus_name: bus_name.to_owned(),
            identity: identity.to_owned(),
            status,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            art_url: None,
            position_us: 0,
            duration_us: 0,
            samples: Vec::new(),
        }
    }

    fn media(snapshot: WidgetSnapshot) -> iskele_core::MediaSnapshot {
        match snapshot {
            WidgetSnapshot::Media(snapshot) => snapshot,
            other => panic!("expected a media snapshot, got {other:?}"),
        }
    }

    fn widget_with(
        players: Vec<PlayerState>,
        art: Box<dyn ArtLoader>,
        cache: &std::path::Path,
    ) -> (MediaWidget, PlayerList, ActionLog, FailFlag) {
        let (bus, players, log) = SharedBus::new(players);
        let fail = Arc::clone(&bus.fail_poll);
        let widget = MediaWidget::from_parts(Box::new(bus), art, cache.to_path_buf());
        (widget, players, log, fail)
    }

    #[test]
    fn playback_status_accepts_spec_values_only() {
        assert_eq!(
            parse_playback_status("Playing"),
            MediaPlaybackStatus::Playing
        );
        assert_eq!(
            parse_playback_status("  Paused  "),
            MediaPlaybackStatus::Paused
        );
        assert_eq!(
            parse_playback_status("Stopped"),
            MediaPlaybackStatus::Stopped
        );
        assert_eq!(
            parse_playback_status("playing"),
            MediaPlaybackStatus::Stopped
        );
        assert_eq!(parse_playback_status(""), MediaPlaybackStatus::Stopped);
    }

    #[test]
    fn mpris_name_filter_keeps_player_instances_only() {
        assert!(is_mpris_player("org.mpris.MediaPlayer2.vlc"));
        assert!(is_mpris_player(
            "org.mpris.MediaPlayer2.chromium.instance123"
        ));
        assert!(!is_mpris_player("org.mpris.MediaPlayer2"));
        assert!(!is_mpris_player("org.freedesktop.DBus"));
        assert!(!is_mpris_player(":1.42"));
    }

    #[test]
    fn metadata_map_reads_mpris_fields() {
        let artists = vec!["Ada".to_owned(), "Grace".to_owned()];
        let fields = metadata(vec![
            (super::KEY_TITLE, owned_variant("Sunset")),
            (super::KEY_ARTIST, owned_variant(artists)),
            (super::KEY_ALBUM, owned_variant("  Horizons  ")),
            (super::KEY_ART_URL, owned_variant("file:///tmp/cover.jpg")),
            (super::KEY_LENGTH, owned_variant(90_000_000_i64)),
        ]);
        let parsed = parse_metadata_map(&fields);
        assert_eq!(parsed.title, "Sunset");
        assert_eq!(parsed.artist, "Ada, Grace");
        assert_eq!(parsed.album, "Horizons");
        assert_eq!(parsed.art_url.as_deref(), Some("file:///tmp/cover.jpg"));
        assert_eq!(parsed.duration_us, 90_000_000);
    }

    #[test]
    fn metadata_map_accepts_loose_player_types() {
        let string_artist = metadata(vec![(super::KEY_ARTIST, owned_variant("Solo"))]);
        assert_eq!(parse_metadata_map(&string_artist).artist, "Solo");

        let unsigned = metadata(vec![(super::KEY_LENGTH, owned_variant(5_000_000_u64))]);
        assert_eq!(parse_metadata_map(&unsigned).duration_us, 5_000_000);

        let narrow = metadata(vec![(super::KEY_LENGTH, owned_variant(2_500_000_i32))]);
        assert_eq!(parse_metadata_map(&narrow).duration_us, 2_500_000);

        let negative = metadata(vec![(super::KEY_LENGTH, owned_variant(-20_i64))]);
        assert_eq!(parse_metadata_map(&negative).duration_us, 0);

        let empty_art = metadata(vec![(super::KEY_ART_URL, owned_variant("   "))]);
        assert_eq!(parse_metadata_map(&empty_art).art_url, None);

        let numbers = metadata(vec![(super::KEY_ARTIST, owned_variant(vec![1_i32, 2]))]);
        assert_eq!(parse_metadata_map(&numbers).artist, "");

        let missing = metadata(vec![]);
        let parsed = parse_metadata_map(&missing);
        assert_eq!(parsed.title, "");
        assert_eq!(parsed.artist, "");
        assert_eq!(parsed.album, "");
        assert_eq!(parsed.art_url, None);
        assert_eq!(parsed.duration_us, 0);
    }

    #[test]
    fn blank_identity_falls_back_to_the_bus_suffix() {
        assert_eq!(display_name("  ", "org.mpris.MediaPlayer2.vlc"), "vlc");
        assert_eq!(
            display_name("VLC media player", "org.mpris.MediaPlayer2.vlc"),
            "VLC media player"
        );
    }

    #[test]
    fn playback_clock_uses_whole_seconds_and_clamps() {
        assert_eq!(playback_seconds(1_500_000, 5_000_000), (1, 5));
        assert_eq!(playback_seconds(1_999_999, 5_000_000), (1, 5));
        assert_eq!(playback_seconds(-50, 5_000_000), (0, 5));
        assert_eq!(playback_seconds(9_000_000, 5_000_000), (5, 5));
        assert_eq!(playback_seconds(50_000_000, 0), (50, 0));
        assert_eq!(playback_seconds(4_000_000, -10), (4, 0));
        assert_eq!(secs_to_offset_us(3), 3_000_000);
        assert_eq!(secs_to_offset_us(-2), -2_000_000);
        assert_eq!(secs_to_offset_us(i64::MAX), i64::MAX);
    }

    #[test]
    fn waveform_bars_normalize_peaks_into_unit_range() {
        assert_eq!(normalize_waveform_bars(&[1.0, 0.5], 0), Vec::<f32>::new());
        assert_eq!(normalize_waveform_bars(&[], 4), vec![0.0, 0.0, 0.0, 0.0]);
        assert_eq!(normalize_waveform_bars(&[0.0, 0.0], 2), vec![0.0, 0.0]);
        assert_eq!(
            normalize_waveform_bars(&[1.0, 4.0, 2.0, 3.0], 2),
            vec![1.0, 0.75]
        );
        assert_eq!(
            normalize_waveform_bars(&[1.0, 0.5], 4),
            vec![1.0, 0.0, 0.5, 0.0]
        );
        assert_eq!(normalize_waveform_bars(&[-4.0, 2.0], 2), vec![1.0, 0.5]);
        assert_eq!(normalize_waveform_bars(&[0.25], 1), vec![1.0]);
        assert_eq!(
            normalize_waveform_bars(&[f32::NAN, f32::INFINITY, 2.0], 3),
            vec![0.0, 0.0, 1.0]
        );
        assert_eq!(
            normalize_waveform_bars(&[f32::NAN, f32::NEG_INFINITY], 2),
            vec![0.0, 0.0]
        );
    }

    #[test]
    fn fnv1a64_matches_known_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn base64_decodes_padded_payloads() {
        assert_eq!(decode_base64("aGk=").expect("hi"), b"hi");
        assert_eq!(decode_base64("aGVsbG8=").expect("hello"), b"hello");
        assert_eq!(decode_base64("aGk=\n").expect("whitespace"), b"hi");
        assert_eq!(decode_base64(""), Ok(Vec::new()));
        assert_eq!(decode_base64("aGk"), Err(ArtError::BadUrl));
        assert_eq!(decode_base64("!!!!"), Err(ArtError::BadUrl));
        assert_eq!(decode_base64("=Gk="), Err(ArtError::BadUrl));
    }

    #[test]
    fn art_extension_sniffs_magic_then_the_url() {
        assert_eq!(
            art_extension(&[0xFF, 0xD8, 0xFF, 0x00], "https://img/noext"),
            ".jpg"
        );
        assert_eq!(art_extension(b"\x89PNG\r\n", "file:///tmp/x.bin"), ".png");
        assert_eq!(art_extension(b"GIF89a", "file:///tmp/x"), ".gif");
        let mut webp = b"RIFF....WEBP".to_vec();
        webp[4..8].copy_from_slice(b"size");
        assert_eq!(art_extension(&webp, "file:///tmp/x"), ".webp");
        assert_eq!(
            art_extension(b"hi", "https://cdn.example/a.JPEG?x=1"),
            ".jpg"
        );
        assert_eq!(art_extension(b"hi", "https://cdn.example/image"), ".img");
    }

    #[test]
    fn file_and_data_art_are_cached_without_a_remote_loader() {
        let temp = TempDir::new();
        let source = temp.path().join("my art.bin");
        let jpeg = [0xFF, 0xD8, 0xFF, 0x10, 0x20];
        std::fs::write(&source, jpeg).expect("fixture");
        let url = format!("file://{}", source.display()).replace(' ', "%20");
        let cache = temp.path().join("cache");
        let mut remote = CountingArt {
            bytes: HashMapBytes::new(),
            hits: Arc::new(AtomicU32::new(0)),
        };
        let cached = cache_artwork(&cache, &url, &mut remote, 32).expect("cache file art");
        assert_eq!(std::fs::read(&cached).expect("read cache"), jpeg);
        assert!(cached.starts_with(&cache));
        assert!(cached.extension().is_some_and(|ext| ext == "jpg"));
        assert_ne!(cached, source);
        std::fs::remove_file(&source).expect("drop source");
        let again = cache_artwork(&cache, &url, &mut remote, 32).expect("cache hit");
        assert_eq!(again, cached);
        assert_eq!(remote.hits.load(Ordering::Relaxed), 0);

        let data_url = "data:text/plain;base64,aGk=";
        let data_path = cache_artwork(&cache, data_url, &mut remote, 32).expect("data art");
        assert_eq!(std::fs::read(data_path).expect("data bytes"), b"hi");
        let percent = cache_artwork(&cache, "data:text/plain,hello%20art", &mut remote, 32)
            .expect("percent data");
        assert_eq!(std::fs::read(percent).expect("percent bytes"), b"hello art");
        assert_eq!(remote.hits.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn remote_art_urls_cache_fixture_bytes_once() {
        let temp = TempDir::new();
        let url = "https://images.example/cover";
        let hits = Arc::new(AtomicU32::new(0));
        let mut remote = CountingArt {
            bytes: HashMapBytes::from([(url.to_owned(), b"\x89PNG cover".to_vec())]),
            hits: Arc::clone(&hits),
        };
        let cache = temp.path().join("cache");
        let first = cache_artwork(&cache, url, &mut remote, 32).expect("fetch");
        let second = cache_artwork(&cache, url, &mut remote, 32).expect("reuse");
        assert_eq!(first, second);
        assert!(first.extension().is_some_and(|ext| ext == "png"));
        assert_eq!(hits.load(Ordering::Relaxed), 1);
        assert_eq!(std::fs::read(first).expect("png"), b"\x89PNG cover");
    }

    #[test]
    fn art_cache_rejects_bad_urls_and_oversized_payloads() {
        let temp = TempDir::new();
        let cache = temp.path().join("cache");
        let mut remote = CountingArt {
            bytes: HashMapBytes::from([("https://cdn.example/big".to_owned(), vec![1, 2, 3, 4])]),
            hits: Arc::new(AtomicU32::new(0)),
        };
        assert_eq!(
            cache_artwork(&cache, "file://files.example/tmp/a.jpg", &mut remote, 32),
            Err(ArtError::UnsupportedHost)
        );
        assert_eq!(
            cache_artwork(&cache, "file:///tmp/%ZZ.jpg", &mut remote, 32),
            Err(ArtError::BadUrl)
        );
        assert_eq!(
            cache_artwork(&cache, "file:///tmp/%00.jpg", &mut remote, 32),
            Err(ArtError::BadUrl)
        );
        assert!(matches!(
            cache_artwork(
                &cache,
                "file:///tmp/iskele-missing-art.jpg",
                &mut remote,
                32
            ),
            Err(ArtError::Io(_))
        ));
        assert_eq!(
            cache_artwork(&cache, "ftp://example/a.jpg", &mut remote, 32),
            Err(ArtError::UnsupportedScheme)
        );
        assert_eq!(
            cache_artwork(&cache, "https://cdn.example/big", &mut remote, 3),
            Err(ArtError::TooLarge)
        );
        assert_eq!(
            cache_artwork(&cache, "data:text/plain,", &mut remote, 32),
            Err(ArtError::Empty)
        );
        assert_eq!(
            cache_artwork(&cache, "https://cdn.example/missing", &mut remote, 32),
            Err(ArtError::Missing)
        );
    }

    #[test]
    fn localhost_file_url_reads_the_decoded_path() {
        let temp = TempDir::new();
        let source = temp.path().join("caf\u{e9}.bin");
        std::fs::write(&source, b"cover").expect("fixture");
        let encoded = source.to_string_lossy().replace('é', "%C3%A9");
        let url = format!("file://localhost{encoded}");
        let mut remote = CountingArt {
            bytes: HashMapBytes::new(),
            hits: Arc::new(AtomicU32::new(0)),
        };
        let cached = cache_artwork(temp.path(), &url, &mut remote, 32).expect("localhost file");
        assert_eq!(std::fs::read(cached).expect("bytes"), b"cover");
    }

    #[test]
    fn art_cache_dir_prefers_xdg_then_home_then_temp() {
        let temp = std::path::Path::new("/tmp/fallback");
        assert_eq!(
            art_cache_dir(Some("/var/cache"), Some("/home/user"), temp),
            PathBuf::from("/var/cache/iskele/media")
        );
        assert_eq!(
            art_cache_dir(Some("  "), Some("/home/user"), temp),
            PathBuf::from("/home/user/.cache/iskele/media")
        );
        assert_eq!(
            art_cache_dir(None, Some(""), temp),
            temp.join("iskele").join("media")
        );
    }

    #[test]
    fn parsed_metadata_is_what_the_widget_publishes() {
        let artists = vec!["Ada".to_owned(), "Grace".to_owned()];
        let fields = metadata(vec![
            (super::KEY_TITLE, owned_variant("Sunset")),
            (super::KEY_ARTIST, owned_variant(artists)),
            (super::KEY_ALBUM, owned_variant("Horizons")),
            (super::KEY_LENGTH, owned_variant(5_000_000_i64)),
        ]);
        let parsed = parse_metadata_map(&fields);
        let mut player = blank_player(
            "org.mpris.MediaPlayer2.demo",
            "Demo",
            MediaPlaybackStatus::Playing,
        );
        player.title = parsed.title.clone();
        player.artist = parsed.artist.clone();
        player.album = parsed.album.clone();
        player.duration_us = parsed.duration_us;
        player.position_us = 2_500_000;
        player.samples = vec![1.0, 4.0, 2.0, 3.0];
        let temp = TempDir::new();
        let (mut widget, _, _, _) =
            widget_with(vec![player.clone()], Box::new(RejectRemoteArt), temp.path());
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.player_name, "Demo");
        assert_eq!(snap.status, MediaPlaybackStatus::Playing);
        assert_eq!(snap.title, parsed.title);
        assert_eq!(snap.artist, parsed.artist);
        assert_eq!(snap.album, parsed.album);
        assert_eq!(snap.position_secs, 2);
        assert_eq!(snap.duration_secs, 5);
        assert_eq!(
            snap.waveform_bars,
            normalize_waveform_bars(&player.samples, COMPACT_WAVEFORM_BARS)
        );
        assert_eq!(widget.id(), WidgetId::Media);
    }

    #[test]
    fn no_session_polls_a_stopped_snapshot_and_actions_fail() {
        let temp = TempDir::new();
        let mut widget = MediaWidget::from_parts(
            Box::new(IdleMediaBus),
            Box::new(RejectRemoteArt),
            temp.path().to_path_buf(),
        );
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.status, MediaPlaybackStatus::Stopped);
        assert_eq!(snap.player_name, "");
        assert_eq!(snap.title, "");
        assert_eq!(snap.artist, "");
        assert_eq!(snap.album, "");
        assert_eq!(snap.art_path, None);
        assert_eq!(snap.position_secs, 0);
        assert_eq!(snap.duration_secs, 0);
        assert_eq!(snap.waveform_bars, vec![0.0; COMPACT_WAVEFORM_BARS]);
        let err = widget
            .handle_action(WidgetAction::MediaPlayPause)
            .expect_err("no player");
        assert!(err.to_string().contains("no active media player"));
        assert!(widget.handle_action(WidgetAction::MediaNext).is_err());
        assert!(widget.handle_action(WidgetAction::MediaPrevious).is_err());
        assert!(
            widget
                .handle_action(WidgetAction::MediaSeekSecs(5))
                .is_err()
        );
    }

    #[test]
    fn dbus_failure_returns_a_stopped_snapshot() {
        let temp = TempDir::new();
        let (mut widget, _, _, fail) =
            widget_with(Vec::new(), Box::new(RejectRemoteArt), temp.path());
        fail.store(true, Ordering::Relaxed);
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.status, MediaPlaybackStatus::Stopped);
        assert_eq!(snap.waveform_bars, vec![0.0; COMPACT_WAVEFORM_BARS]);
        let err = widget
            .handle_action(WidgetAction::MediaNext)
            .expect_err("bus down");
        assert!(err.to_string().contains("session bus unavailable"));
    }

    #[test]
    fn transport_targets_the_playing_player_and_updates_the_snapshot() {
        let temp = TempDir::new();
        let paused = blank_player(
            "org.mpris.MediaPlayer2.a",
            "Paused",
            MediaPlaybackStatus::Paused,
        );
        let mut playing = blank_player(
            "org.mpris.MediaPlayer2.b",
            "Playing",
            MediaPlaybackStatus::Playing,
        );
        playing.title = "Live".to_owned();
        playing.position_us = 10_000_000;
        playing.duration_us = 12_000_000;
        let (mut widget, _, log, _) = widget_with(
            vec![paused, playing],
            Box::new(RejectRemoteArt),
            temp.path(),
        );
        widget
            .handle_action(WidgetAction::MediaPlayPause)
            .expect("pause");
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.player_name, "Playing");
        assert_eq!(snap.status, MediaPlaybackStatus::Paused);
        assert_eq!(
            log.lock().expect("log").as_slice(),
            ["play_pause org.mpris.MediaPlayer2.b"]
        );

        widget.handle_action(WidgetAction::MediaNext).expect("next");
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.title, "Live #next");
        assert_eq!(snap.position_secs, 0);

        widget
            .handle_action(WidgetAction::MediaPrevious)
            .expect("previous");
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.title, "Live #next #previous");

        widget
            .handle_action(WidgetAction::MediaSeekSecs(5))
            .expect("seek forward");
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.position_secs, 5);
        widget
            .handle_action(WidgetAction::MediaSeekSecs(-3))
            .expect("seek back");
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.position_secs, 2);
    }

    #[test]
    fn seek_clamps_to_the_track_and_prefers_the_last_player_when_idle() {
        let temp = TempDir::new();
        let mut player = blank_player(
            "org.mpris.MediaPlayer2.b",
            "Player",
            MediaPlaybackStatus::Playing,
        );
        player.position_us = 10_000_000;
        player.duration_us = 12_000_000;
        let other = blank_player(
            "org.mpris.MediaPlayer2.a",
            "Other",
            MediaPlaybackStatus::Paused,
        );
        let (mut widget, players, log, _) =
            widget_with(vec![other, player], Box::new(RejectRemoteArt), temp.path());
        widget
            .handle_action(WidgetAction::MediaSeekSecs(5))
            .expect("seek");
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.position_secs, 12);
        assert_eq!(snap.duration_secs, 12);
        assert_eq!(
            log.lock().expect("log").as_slice(),
            ["seek org.mpris.MediaPlayer2.b 5000000"]
        );

        players
            .lock()
            .expect("players")
            .iter_mut()
            .for_each(|player| {
                player.status = MediaPlaybackStatus::Paused;
            });
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.player_name, "Player");

        widget
            .handle_action(WidgetAction::MediaSeekSecs(-100))
            .expect("rewind");
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.position_secs, 0);
        assert_eq!(snap.player_name, "Player");
    }

    #[test]
    fn playing_player_replaces_the_preferred_paused_one() {
        let temp = TempDir::new();
        let first = blank_player(
            "org.mpris.MediaPlayer2.a",
            "First",
            MediaPlaybackStatus::Paused,
        );
        let second = blank_player(
            "org.mpris.MediaPlayer2.b",
            "Second",
            MediaPlaybackStatus::Paused,
        );
        let (mut widget, players, _, _) =
            widget_with(vec![first, second], Box::new(RejectRemoteArt), temp.path());
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.player_name, "First");
        players.lock().expect("players")[1].status = MediaPlaybackStatus::Playing;
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.player_name, "Second");
    }

    #[test]
    fn widget_caches_file_art_and_omits_remote_art_it_cannot_fetch() {
        let temp = TempDir::new();
        let source = temp.path().join("cover.jpg");
        std::fs::write(&source, [0xFF, 0xD8, 0xFF, 0x01]).expect("cover");
        let url = format!("file://{}", source.display());
        let mut player = blank_player(
            "org.mpris.MediaPlayer2.demo",
            "Demo",
            MediaPlaybackStatus::Playing,
        );
        player.title = "With art".to_owned();
        player.art_url = Some(url);
        let (mut widget, players, _, _) =
            widget_with(vec![player], Box::new(RejectRemoteArt), temp.path());
        let snap = media(widget.poll_snapshot().expect("poll"));
        let art_path = snap.art_path.expect("cached art");
        assert_eq!(
            std::fs::read(&art_path).expect("art"),
            [0xFF, 0xD8, 0xFF, 0x01]
        );
        assert!(art_path.starts_with(temp.path()));

        players.lock().expect("players")[0].art_url =
            Some("https://images.example/a.jpg".to_owned());
        players.lock().expect("players")[0].title = "Remote".to_owned();
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.title, "Remote");
        assert_eq!(snap.art_path, None);
    }

    #[test]
    fn empty_player_list_and_foreign_actions_fail_cleanly() {
        let temp = TempDir::new();
        let (mut widget, _, _, _) = widget_with(Vec::new(), Box::new(RejectRemoteArt), temp.path());
        let snap = media(widget.poll_snapshot().expect("poll"));
        assert_eq!(snap.status, MediaPlaybackStatus::Stopped);
        assert!(widget.handle_action(WidgetAction::MediaPlayPause).is_err());
        let err = widget
            .handle_action(WidgetAction::RefreshWeather)
            .expect_err("foreign");
        assert!(err.to_string().contains("does not handle"));

        let mut registry = crate::WidgetRegistry::new();
        let (widget, _, _, _) = widget_with(
            vec![blank_player(
                "org.mpris.MediaPlayer2.demo",
                "Demo",
                MediaPlaybackStatus::Stopped,
            )],
            Box::new(RejectRemoteArt),
            temp.path(),
        );
        registry.register(Box::new(widget));
        let snap = media(registry.poll(WidgetId::Media).expect("registry poll"));
        assert_eq!(snap.player_name, "Demo");
    }

    #[test]
    fn stopped_players_sort_by_bus_name() {
        let players = vec![
            blank_player(
                "org.mpris.MediaPlayer2.z",
                "Zed",
                MediaPlaybackStatus::Stopped,
            ),
            blank_player(
                "org.mpris.MediaPlayer2.a",
                "Aye",
                MediaPlaybackStatus::Stopped,
            ),
        ];
        let selected = select_player(&players, None).expect("player");
        assert_eq!(selected.identity, "Aye");
        let preferred =
            select_player(&players, Some("org.mpris.MediaPlayer2.z")).expect("preferred");
        assert_eq!(preferred.identity, "Zed");
    }
}
