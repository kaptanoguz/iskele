//! Open-Meteo weather client with a memory and disk TTL cache.
//!
//! Implements [`WidgetProvider`] for [`WidgetId::Weather`]. A query is either
//! coordinates or a city name. City names are resolved through the Open-Meteo
//! geocoder, then the current conditions and daily forecast are fetched from
//! the forecast API. No API key is required.
//!
//! [`WidgetAction::RefreshWeather`] always attempts a new request.
//! [`WidgetProvider::poll_snapshot`] reuses a fresh snapshot and, when the
//! network or the payload fails, returns the last cached snapshot instead.

use iskele_core::{
    IskeleError, Result, WeatherForecastDay, WeatherSnapshot, WidgetAction, WidgetId,
    WidgetProvider, WidgetSnapshot,
};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FORECAST_ENDPOINT: &str = "https://api.open-meteo.com/v1/forecast";
const GEOCODING_ENDPOINT: &str = "https://geocoding-api.open-meteo.com/v1/search";
const USER_AGENT: &str = "iskele-widgets/0.1 (+https://github.com/kaptanoguz/iskele)";
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_CITY_CHARS: usize = 120;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Default interval before a cached forecast is fetched again.
pub const DEFAULT_TTL: Duration = Duration::from_secs(15 * 60);

/// Default number of daily forecast rows requested from Open-Meteo.
pub const DEFAULT_FORECAST_DAYS: u8 = 7;

/// Where to load weather for the widget.
#[derive(Debug, Clone, PartialEq)]
pub enum WeatherQuery {
    /// Use a known point. `label` is shown as-is when it is non-empty.
    Coordinates {
        latitude: f64,
        longitude: f64,
        label: Option<String>,
    },
    /// Resolve `name` with the Open-Meteo geocoding API.
    City { name: String },
}

impl WeatherQuery {
    fn normalized(self) -> Result<Self> {
        match self {
            Self::Coordinates {
                latitude,
                longitude,
                label,
            } => {
                validate_latitude(latitude)?;
                validate_longitude(longitude)?;
                let label = label
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty());
                Ok(Self::Coordinates {
                    latitude,
                    longitude,
                    label,
                })
            }
            Self::City { name } => {
                let name = name.trim().to_owned();
                validate_city(&name)?;
                Ok(Self::City { name })
            }
        }
    }

    fn cache_key(&self) -> String {
        match self {
            Self::Coordinates {
                latitude,
                longitude,
                ..
            } => format!("coords:{latitude:.6}:{longitude:.6}"),
            Self::City { name } => format!("city:{name}"),
        }
    }
}

/// Blocking HTTP GET used by the weather backend.
///
/// [`UreqFetcher`] is the production client. Tests supply an in-memory
/// implementation and must not open a socket.
pub trait WeatherFetcher: Send + Sync {
    /// Fetch the response body for `url`.
    fn get(&self, url: &str) -> Result<String>;
}

/// Wall-clock seconds used for cache timestamps and TTL checks.
pub trait UnixClock: Send + Sync {
    /// Current Unix time in seconds.
    fn unix_secs(&self) -> i64;
}

/// Production HTTP client for Open-Meteo.
#[derive(Clone)]
pub struct UreqFetcher {
    agent: ureq::Agent,
}

impl UreqFetcher {
    /// Build a client with a 10 second timeout.
    #[must_use]
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build();
        Self {
            agent: config.into(),
        }
    }
}

impl Default for UreqFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for UreqFetcher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UreqFetcher")
            .finish_non_exhaustive()
    }
}

impl WeatherFetcher for UreqFetcher {
    fn get(&self, url: &str) -> Result<String> {
        let mut response = self
            .agent
            .get(url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .call()
            .map_err(|err| {
                IskeleError::Widget(format!("Open-Meteo request failed for {url}: {err}"))
            })?;
        let text = response.body_mut().read_to_string().map_err(|err| {
            IskeleError::Widget(format!(
                "Open-Meteo response could not be read for {url}: {err}"
            ))
        })?;
        if text.len() > MAX_BODY_BYTES {
            return Err(IskeleError::Widget(format!(
                "Open-Meteo response for {url} exceeded {MAX_BODY_BYTES} bytes"
            )));
        }
        Ok(text)
    }
}

/// Production clock based on [`SystemTime`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl UnixClock for SystemClock {
    fn unix_secs(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(duration) => i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
            Err(_) => 0,
        }
    }
}

/// Open-Meteo weather provider.
#[derive(Debug)]
pub struct WeatherWidget<F, C> {
    query: WeatherQuery,
    fetcher: F,
    clock: C,
    ttl_secs: u64,
    forecast_days: u8,
    cache_dir: Option<PathBuf>,
    disk_loaded: bool,
    cache: Option<WeatherSnapshot>,
}

impl WeatherWidget<UreqFetcher, SystemClock> {
    /// Widget that calls Open-Meteo and stores the cache under the user cache directory.
    pub fn system(query: WeatherQuery) -> Result<Self> {
        let widget = Self::new(query, UreqFetcher::new(), SystemClock)?;
        Ok(match default_cache_dir() {
            Some(dir) => widget.with_cache_dir(dir),
            None => widget,
        })
    }
}

impl<F, C> WeatherWidget<F, C>
where
    F: WeatherFetcher,
    C: UnixClock,
{
    /// Create a widget. `fetcher` and `clock` are injected so tests stay offline.
    pub fn new(query: WeatherQuery, fetcher: F, clock: C) -> Result<Self> {
        Ok(Self {
            query: query.normalized()?,
            fetcher,
            clock,
            ttl_secs: DEFAULT_TTL.as_secs(),
            forecast_days: DEFAULT_FORECAST_DAYS,
            cache_dir: None,
            disk_loaded: false,
            cache: None,
        })
    }

    /// Cache lifetime. Sub-second values truncate to `0`, which refetches on every poll.
    #[must_use]
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl_secs = ttl.as_secs();
        self
    }

    /// How many daily rows to request. Values are clamped to `1..=16`.
    #[must_use]
    pub fn with_forecast_days(mut self, days: u8) -> Self {
        self.forecast_days = days.clamp(1, 16);
        self
    }

    /// Directory for the on-disk snapshot. Set this before the first poll.
    #[must_use]
    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(dir.into());
        self.disk_loaded = false;
        self
    }

    /// Query after normalization.
    #[must_use]
    pub fn query(&self) -> &WeatherQuery {
        &self.query
    }

    /// Last snapshot held in memory, including a stale one.
    #[must_use]
    pub fn cached_snapshot(&self) -> Option<&WeatherSnapshot> {
        self.cache.as_ref()
    }

    fn ensure_disk_loaded(&mut self) {
        if self.disk_loaded {
            return;
        }
        self.disk_loaded = true;
        let Some(dir) = &self.cache_dir else {
            return;
        };
        if self.cache.is_some() {
            return;
        }
        let path = cache_path(dir, &self.query);
        if let Ok(snapshot) = read_cache(&path) {
            self.cache = Some(snapshot);
        }
    }

    fn is_fresh(&self, now: i64) -> bool {
        self.cache
            .as_ref()
            .is_some_and(|snapshot| cache_is_fresh(snapshot, now, self.ttl_secs))
    }

    fn refresh(&mut self, now: i64) -> Result<()> {
        let snapshot = self.fetch_snapshot(now)?;
        self.persist(&snapshot);
        self.cache = Some(snapshot);
        Ok(())
    }

    fn fetch_snapshot(&self, now: i64) -> Result<WeatherSnapshot> {
        let (latitude, longitude, location) = self.resolve_place()?;
        let body = self
            .fetcher
            .get(&forecast_url(latitude, longitude, self.forecast_days))?;
        parse_forecast(&body, &location, now)
    }

    fn resolve_place(&self) -> Result<(f64, f64, String)> {
        match &self.query {
            WeatherQuery::Coordinates {
                latitude,
                longitude,
                label,
            } => {
                let location = label
                    .clone()
                    .unwrap_or_else(|| coordinate_label(*latitude, *longitude));
                Ok((*latitude, *longitude, location))
            }
            WeatherQuery::City { name } => {
                let body = self.fetcher.get(&geocoding_url(name))?;
                let place = parse_geocoding(&body, name)?;
                Ok((place.latitude, place.longitude, place.label))
            }
        }
    }

    fn persist(&self, snapshot: &WeatherSnapshot) {
        let Some(dir) = &self.cache_dir else {
            return;
        };
        let path = cache_path(dir, &self.query);
        // A disk failure still leaves the memory snapshot usable.
        let _ = write_cache(&path, snapshot);
    }

    fn cached_widget_snapshot(&self) -> Result<WidgetSnapshot> {
        self.cache
            .clone()
            .map(WidgetSnapshot::Weather)
            .ok_or_else(|| IskeleError::Widget("weather snapshot is unavailable".to_owned()))
    }
}

impl<F, C> WidgetProvider for WeatherWidget<F, C>
where
    F: WeatherFetcher,
    C: UnixClock,
{
    fn id(&self) -> WidgetId {
        WidgetId::Weather
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        self.ensure_disk_loaded();
        let now = self.clock.unix_secs();
        if !self.is_fresh(now) {
            if let Err(error) = self.refresh(now) {
                if self.cache.is_none() {
                    return Err(error);
                }
            }
        }
        self.cached_widget_snapshot()
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        match action {
            WidgetAction::RefreshWeather => {
                self.ensure_disk_loaded();
                let now = self.clock.unix_secs();
                self.refresh(now)
            }
            WidgetAction::SetWeatherCity(name) => {
                let next_query = WeatherQuery::City { name }.normalized()?;
                self.query = next_query;
                self.cache = None;
                self.disk_loaded = false;
                self.ensure_disk_loaded();
                let now = self.clock.unix_secs();
                self.refresh(now)
            }
            other => Err(IskeleError::Widget(format!(
                "weather widget does not handle action {other:?}"
            ))),
        }
    }
}

fn default_cache_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|dir| dir.join("iskele").join("weather"))
}

fn validate_latitude(latitude: f64) -> Result<()> {
    if latitude.is_finite() && (-90.0..=90.0).contains(&latitude) {
        Ok(())
    } else {
        Err(IskeleError::Widget(
            "weather latitude must be a finite number from -90 to 90".to_owned(),
        ))
    }
}

fn validate_longitude(longitude: f64) -> Result<()> {
    if longitude.is_finite() && (-180.0..=180.0).contains(&longitude) {
        Ok(())
    } else {
        Err(IskeleError::Widget(
            "weather longitude must be a finite number from -180 to 180".to_owned(),
        ))
    }
}

fn validate_city(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(IskeleError::Widget("weather city name is empty".to_owned()));
    }
    if name.chars().count() > MAX_CITY_CHARS {
        return Err(IskeleError::Widget(
            "weather city name is too long".to_owned(),
        ));
    }
    Ok(())
}

fn coordinate_label(latitude: f64, longitude: f64) -> String {
    format!("{latitude:.4}, {longitude:.4}")
}

fn forecast_url(latitude: f64, longitude: f64, days: u8) -> String {
    format!(
        "{FORECAST_ENDPOINT}?latitude={latitude:.6}&longitude={longitude:.6}&current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m&daily=weather_code,temperature_2m_max,temperature_2m_min&forecast_days={days}&timezone=auto&wind_speed_unit=kmh"
    )
}

fn geocoding_url(name: &str) -> String {
    format!(
        "{GEOCODING_ENDPOINT}?name={}&count=1&language=en&format=json",
        encode_query_component(name)
    )
}

fn encode_query_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(*byte));
            }
            _ => {
                encoded.push('%');
                encoded.push(char::from(HEX[usize::from(byte >> 4)]));
                encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
            }
        }
    }
    encoded
}

fn cache_is_fresh(snapshot: &WeatherSnapshot, now: i64, ttl_secs: u64) -> bool {
    let Some(age) = now.checked_sub(snapshot.updated_epoch_secs) else {
        return false;
    };
    let Ok(age) = u64::try_from(age) else {
        return false;
    };
    age < ttl_secs
}

fn cache_path(dir: &Path, query: &WeatherQuery) -> PathBuf {
    dir.join(format!(
        "weather-{:016x}.json",
        fnv1a64(query.cache_key().as_bytes())
    ))
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn read_cache(path: &Path) -> Result<WeatherSnapshot> {
    let text = fs::read_to_string(path).map_err(|source| IskeleError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    Ok(serde_json::from_str(&text)?)
}

fn write_cache(path: &Path, snapshot: &WeatherSnapshot) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| IskeleError::Io {
            path: Some(parent.to_path_buf()),
            source,
        })?;
    }
    let text = serde_json::to_string(snapshot)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text).map_err(|source| IskeleError::Io {
        path: Some(temporary.clone()),
        source,
    })?;
    fs::rename(&temporary, path).map_err(|source| IskeleError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct ForecastResponse {
    current: CurrentBlock,
    daily: DailyBlock,
}

#[derive(Debug, Deserialize)]
struct CurrentBlock {
    temperature_2m: f32,
    relative_humidity_2m: f32,
    apparent_temperature: f32,
    weather_code: i64,
    wind_speed_10m: f32,
}

#[derive(Debug, Deserialize)]
struct DailyBlock {
    time: Vec<String>,
    weather_code: Vec<i64>,
    temperature_2m_max: Vec<f32>,
    temperature_2m_min: Vec<f32>,
}

#[derive(Debug, Deserialize)]
struct GeocodingResponse {
    results: Option<Vec<GeocodingHit>>,
}

#[derive(Debug, Deserialize)]
struct GeocodingHit {
    name: String,
    latitude: f64,
    longitude: f64,
    country: Option<String>,
    admin1: Option<String>,
}

#[derive(Debug)]
struct ResolvedPlace {
    latitude: f64,
    longitude: f64,
    label: String,
}

fn parse_forecast(body: &str, location: &str, updated_epoch_secs: i64) -> Result<WeatherSnapshot> {
    let parsed: ForecastResponse = serde_json::from_str(body)?;
    let weather_code = u16::try_from(parsed.current.weather_code).map_err(|_| {
        IskeleError::Widget(format!(
            "Open-Meteo weather code {} is out of range",
            parsed.current.weather_code
        ))
    })?;
    Ok(WeatherSnapshot {
        location: location.to_owned(),
        temperature_c: require_finite(parsed.current.temperature_2m, "temperature_2m")?,
        feels_like_c: require_finite(parsed.current.apparent_temperature, "apparent_temperature")?,
        humidity_pct: humidity_pct(parsed.current.relative_humidity_2m),
        wind_kmh: require_finite(parsed.current.wind_speed_10m, "wind_speed_10m")?,
        weather_code,
        summary: weather_summary(weather_code),
        forecast: forecast_days(&parsed.daily),
        updated_epoch_secs,
    })
}

fn forecast_days(daily: &DailyBlock) -> Vec<WeatherForecastDay> {
    let len = daily
        .time
        .len()
        .min(daily.weather_code.len())
        .min(daily.temperature_2m_min.len())
        .min(daily.temperature_2m_max.len());
    (0..len)
        .filter_map(|index| forecast_day(daily, index))
        .collect()
}

fn forecast_day(daily: &DailyBlock, index: usize) -> Option<WeatherForecastDay> {
    let code = u16::try_from(daily.weather_code.get(index).copied()?).ok()?;
    let temp_min_c = daily.temperature_2m_min.get(index).copied()?;
    let temp_max_c = daily.temperature_2m_max.get(index).copied()?;
    if !temp_min_c.is_finite() || !temp_max_c.is_finite() {
        return None;
    }
    Some(WeatherForecastDay {
        date: daily.time.get(index)?.clone(),
        temp_min_c,
        temp_max_c,
        weather_code: code,
        summary: weather_summary(code),
    })
}

fn parse_geocoding(body: &str, query_name: &str) -> Result<ResolvedPlace> {
    let parsed: GeocodingResponse = serde_json::from_str(body)?;
    let Some(hit) = parsed
        .results
        .and_then(|results| results.into_iter().next())
    else {
        return Err(IskeleError::NotFound(format!(
            "Open-Meteo geocoding returned no match for {query_name}"
        )));
    };
    validate_latitude(hit.latitude)?;
    validate_longitude(hit.longitude)?;
    let label = place_label(&hit.name, hit.admin1.as_deref(), hit.country.as_deref());
    let label = if label.is_empty() {
        query_name.to_owned()
    } else {
        label
    };
    Ok(ResolvedPlace {
        latitude: hit.latitude,
        longitude: hit.longitude,
        label,
    })
}

fn place_label(name: &str, admin1: Option<&str>, country: Option<&str>) -> String {
    let name = name.trim();
    let mut parts = Vec::with_capacity(3);
    if !name.is_empty() {
        parts.push(name);
    }
    if let Some(admin) = admin1.map(str::trim).filter(|admin| !admin.is_empty()) {
        if !admin.eq_ignore_ascii_case(name) {
            parts.push(admin);
        }
    }
    if let Some(country) = country.map(str::trim).filter(|country| !country.is_empty()) {
        if !parts.iter().any(|part| part.eq_ignore_ascii_case(country)) {
            parts.push(country);
        }
    }
    parts.join(", ")
}

fn require_finite(value: f32, field: &str) -> Result<f32> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(IskeleError::Widget(format!(
            "Open-Meteo field {field} is not finite"
        )))
    }
}

fn humidity_pct(value: f32) -> u8 {
    if !value.is_finite() {
        return 0;
    }
    let rounded = value.round();
    if rounded <= 0.0 {
        0
    } else if rounded >= 100.0 {
        100
    } else {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            rounded as u8
        }
    }
}

fn weather_summary(code: u16) -> String {
    match known_summary(code) {
        Some(summary) => summary.to_owned(),
        None => format!("Unknown ({code})"),
    }
}

fn known_summary(code: u16) -> Option<&'static str> {
    Some(match code {
        0 => "Clear sky",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 => "Fog",
        48 => "Depositing rime fog",
        51 => "Light drizzle",
        53 => "Moderate drizzle",
        55 => "Dense drizzle",
        56 => "Light freezing drizzle",
        57 => "Dense freezing drizzle",
        61 => "Slight rain",
        63 => "Moderate rain",
        65 => "Heavy rain",
        66 => "Light freezing rain",
        67 => "Heavy freezing rain",
        71 => "Slight snow",
        73 => "Moderate snow",
        75 => "Heavy snow",
        77 => "Snow grains",
        80 => "Slight rain showers",
        81 => "Moderate rain showers",
        82 => "Violent rain showers",
        85 => "Slight snow showers",
        86 => "Heavy snow showers",
        95 => "Thunderstorm",
        96 => "Thunderstorm with slight hail",
        99 => "Thunderstorm with heavy hail",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WidgetRegistry;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    const FORECAST_OVERCAST: &str = include_str!("../fixtures/forecast_overcast.json");
    const FORECAST_CLEAR: &str = include_str!("../fixtures/forecast_clear.json");
    const GEOCODE_ISTANBUL: &str = include_str!("../fixtures/geocode_istanbul.json");
    const GEOCODE_EMPTY: &str = include_str!("../fixtures/geocode_empty.json");
    const GEOCODE_KADIKOY: &str = include_str!("../fixtures/geocode_kadikoy.json");
    const EPOCH: i64 = 1_765_920_000;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    #[derive(Clone, Debug)]
    struct ManualClock {
        secs: Arc<std::sync::atomic::AtomicI64>,
    }

    impl ManualClock {
        fn new(secs: i64) -> Self {
            Self {
                secs: Arc::new(std::sync::atomic::AtomicI64::new(secs)),
            }
        }

        fn set(&self, secs: i64) {
            self.secs.store(secs, Ordering::Relaxed);
        }
    }

    impl UnixClock for ManualClock {
        fn unix_secs(&self) -> i64 {
            self.secs.load(Ordering::Relaxed)
        }
    }

    #[derive(Clone)]
    struct SharedFixtures {
        log: Arc<Mutex<Vec<String>>>,
        geocode: Arc<Mutex<std::result::Result<String, String>>>,
        forecast: Arc<Mutex<std::result::Result<String, String>>>,
    }

    impl Default for SharedFixtures {
        fn default() -> Self {
            Self {
                log: Arc::new(Mutex::new(Vec::new())),
                geocode: Arc::new(Mutex::new(Err("no geocode fixture".to_owned()))),
                forecast: Arc::new(Mutex::new(Err("no forecast fixture".to_owned()))),
            }
        }
    }

    impl SharedFixtures {
        fn online() -> Self {
            let fixtures = Self::default();
            fixtures.set_geocode(Ok(GEOCODE_ISTANBUL.to_owned()));
            fixtures.set_forecast(Ok(FORECAST_OVERCAST.to_owned()));
            fixtures
        }

        fn calls(&self) -> Vec<String> {
            lock(&self.log).clone()
        }

        fn set_forecast(&self, result: std::result::Result<String, String>) {
            *lock(&self.forecast) = result;
        }

        fn set_geocode(&self, result: std::result::Result<String, String>) {
            *lock(&self.geocode) = result;
        }
    }

    impl WeatherFetcher for SharedFixtures {
        fn get(&self, url: &str) -> Result<String> {
            lock(&self.log).push(url.to_owned());
            let slot = if url.starts_with(GEOCODING_ENDPOINT) {
                &self.geocode
            } else if url.starts_with(FORECAST_ENDPOINT) {
                &self.forecast
            } else {
                return Err(IskeleError::Widget(format!(
                    "unexpected weather url: {url}"
                )));
            };
            match lock(slot).clone() {
                Ok(body) => Ok(body),
                Err(message) => Err(IskeleError::Widget(message)),
            }
        }
    }

    struct TempCache(PathBuf);

    impl TempCache {
        fn new() -> Self {
            let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("iskele-weather-{}-{n}", std::process::id()));
            fs::create_dir_all(&path).expect("create temp cache");
            Self(path)
        }
    }

    impl Drop for TempCache {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn coords(label: Option<&str>) -> WeatherQuery {
        WeatherQuery::Coordinates {
            latitude: 41.01384,
            longitude: 28.94966,
            label: label.map(str::to_owned),
        }
    }

    fn widget(
        query: WeatherQuery,
        fetcher: SharedFixtures,
        clock: ManualClock,
    ) -> WeatherWidget<SharedFixtures, ManualClock> {
        WeatherWidget::new(query, fetcher, clock)
            .expect("query")
            .with_ttl(Duration::from_secs(900))
    }

    fn weather(snapshot: WidgetSnapshot) -> WeatherSnapshot {
        match snapshot {
            WidgetSnapshot::Weather(weather) => weather,
            other => panic!("expected weather snapshot, got {other:?}"),
        }
    }

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn provider_types_are_send_and_sync() {
        assert_send_sync::<UreqFetcher>();
        assert_send_sync::<SystemClock>();
        assert_send_sync::<WeatherWidget<UreqFetcher, SystemClock>>();
        assert_send_sync::<WeatherWidget<SharedFixtures, ManualClock>>();
    }

    #[test]
    fn parses_fixture_forecast_for_coordinates() {
        let fetcher = SharedFixtures::online();
        let clock = ManualClock::new(EPOCH);
        let mut provider = widget(coords(Some("Istanbul")), fetcher.clone(), clock);
        let snapshot = weather(provider.poll_snapshot().expect("poll"));

        assert_eq!(snapshot.location, "Istanbul");
        assert_eq!(snapshot.temperature_c, 8.4);
        assert_eq!(snapshot.feels_like_c, 5.1);
        assert_eq!(snapshot.humidity_pct, 72);
        assert_eq!(snapshot.wind_kmh, 12.6);
        assert_eq!(snapshot.weather_code, 3);
        assert_eq!(snapshot.summary, "Overcast");
        assert_eq!(snapshot.updated_epoch_secs, EPOCH);
        assert_eq!(snapshot.forecast.len(), 3);
        assert_eq!(snapshot.forecast[0].date, "2026-12-16");
        assert_eq!(snapshot.forecast[0].temp_min_c, 4.1);
        assert_eq!(snapshot.forecast[0].temp_max_c, 11.2);
        assert_eq!(snapshot.forecast[0].weather_code, 3);
        assert_eq!(snapshot.forecast[0].summary, "Overcast");
        assert_eq!(snapshot.forecast[1].summary, "Slight rain");
        assert_eq!(snapshot.forecast[2].summary, "Clear sky");
        assert_eq!(provider.id(), WidgetId::Weather);

        let calls = fetcher.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].starts_with(FORECAST_ENDPOINT));
        assert!(calls[0].contains("latitude=41.013840"));
        assert!(calls[0].contains("longitude=28.949660"));
        assert!(calls[0].contains("wind_speed_unit=kmh"));
        assert!(calls[0].contains("forecast_days=7"));
        assert!(calls[0].contains(
            "current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m"
        ));
    }

    #[test]
    fn fresh_cache_skips_network_until_ttl_expires() {
        let fetcher = SharedFixtures::online();
        let clock = ManualClock::new(EPOCH);
        let mut provider = widget(coords(Some("Istanbul")), fetcher.clone(), clock.clone());

        provider.poll_snapshot().expect("first");
        provider.poll_snapshot().expect("fresh");
        clock.set(EPOCH + 899);
        provider.poll_snapshot().expect("still fresh");
        assert_eq!(fetcher.calls().len(), 1);

        clock.set(EPOCH + 900);
        let snapshot = weather(provider.poll_snapshot().expect("stale"));
        assert_eq!(snapshot.updated_epoch_secs, EPOCH + 900);
        assert_eq!(fetcher.calls().len(), 2);
    }

    #[test]
    fn zero_ttl_refetches_on_every_poll() {
        let fetcher = SharedFixtures::online();
        let clock = ManualClock::new(EPOCH);
        let mut provider = WeatherWidget::new(coords(Some("Istanbul")), fetcher.clone(), clock)
            .expect("query")
            .with_ttl(Duration::from_millis(500));
        provider.poll_snapshot().expect("first");
        provider.poll_snapshot().expect("second");
        assert_eq!(fetcher.calls().len(), 2);
    }

    #[test]
    fn refresh_bypasses_ttl_and_replaces_the_snapshot() {
        let fetcher = SharedFixtures::online();
        let clock = ManualClock::new(EPOCH);
        let mut provider = widget(coords(Some("Istanbul")), fetcher.clone(), clock);
        let first = weather(provider.poll_snapshot().expect("poll"));
        assert_eq!(first.temperature_c, 8.4);

        fetcher.set_forecast(Ok(FORECAST_CLEAR.to_owned()));
        provider
            .handle_action(WidgetAction::RefreshWeather)
            .expect("refresh");
        let second = weather(provider.poll_snapshot().expect("cached refresh"));
        assert_eq!(second.temperature_c, 11.5);
        assert_eq!(second.summary, "Mainly clear");
        assert_eq!(second.humidity_pct, 60);
        assert_eq!(second.forecast[0].summary, "Mainly clear");
        assert_eq!(fetcher.calls().len(), 2);
    }

    #[test]
    fn poll_returns_stale_cache_when_network_fails() {
        let fetcher = SharedFixtures::online();
        let clock = ManualClock::new(EPOCH);
        let mut provider = widget(coords(Some("Istanbul")), fetcher.clone(), clock.clone());
        provider.poll_snapshot().expect("seed");

        clock.set(EPOCH + 5_000);
        fetcher.set_forecast(Err("offline".to_owned()));
        let snapshot = weather(provider.poll_snapshot().expect("fallback"));
        assert_eq!(snapshot.temperature_c, 8.4);
        assert_eq!(snapshot.updated_epoch_secs, EPOCH);
        assert_eq!(fetcher.calls().len(), 2);
    }

    #[test]
    fn refresh_failure_keeps_cached_snapshot() {
        let fetcher = SharedFixtures::online();
        let clock = ManualClock::new(EPOCH);
        let mut provider = widget(coords(Some("Istanbul")), fetcher.clone(), clock);
        provider.poll_snapshot().expect("seed");
        fetcher.set_forecast(Err("timeout".to_owned()));

        let error = provider
            .handle_action(WidgetAction::RefreshWeather)
            .expect_err("refresh reports the failure");
        assert!(error.to_string().contains("timeout"));

        let snapshot = weather(provider.poll_snapshot().expect("cache remains"));
        assert_eq!(snapshot.temperature_c, 8.4);
        assert_eq!(fetcher.calls().len(), 2);
    }

    #[test]
    fn poll_errors_when_network_fails_without_cache() {
        let fetcher = SharedFixtures::online();
        fetcher.set_forecast(Err("offline".to_owned()));
        let mut provider = widget(coords(None), fetcher, ManualClock::new(EPOCH));
        let error = provider.poll_snapshot().expect_err("no cache");
        assert!(error.to_string().contains("offline"));
        assert!(provider.cached_snapshot().is_none());
    }

    #[test]
    fn forecast_parse_failure_does_not_cache() {
        let fetcher = SharedFixtures::online();
        fetcher.set_forecast(Err("bad json".to_owned()));
        let mut provider = widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        );
        assert!(provider.poll_snapshot().is_err());

        fetcher.set_forecast(Ok(FORECAST_OVERCAST.to_owned()));
        let snapshot = weather(provider.poll_snapshot().expect("recovered"));
        assert_eq!(snapshot.summary, "Overcast");
    }

    #[test]
    fn city_query_geocodes_then_fetches_forecast() {
        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            WeatherQuery::City {
                name: "  Istanbul  ".to_owned(),
            },
            fetcher.clone(),
            ManualClock::new(EPOCH),
        );
        let snapshot = weather(provider.poll_snapshot().expect("poll"));
        assert_eq!(snapshot.location, "Istanbul, Turkey");
        assert_eq!(snapshot.temperature_c, 8.4);

        let calls = fetcher.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].starts_with(GEOCODING_ENDPOINT));
        assert!(calls[0].contains("name=Istanbul"));
        assert!(calls[0].contains("count=1"));
        assert!(calls[1].contains("latitude=41.013840"));
        assert!(calls[1].contains("longitude=28.949660"));

        match provider.query() {
            WeatherQuery::City { name } => assert_eq!(name, "Istanbul"),
            WeatherQuery::Coordinates { .. } => panic!("city query should stay a city query"),
        }
    }

    #[test]
    fn unknown_city_returns_not_found_and_refresh_keeps_previous_city() {
        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            WeatherQuery::City {
                name: "Istanbul".to_owned(),
            },
            fetcher.clone(),
            ManualClock::new(EPOCH),
        );
        provider.poll_snapshot().expect("seed");
        fetcher.set_geocode(Ok(GEOCODE_EMPTY.to_owned()));

        let error = provider
            .handle_action(WidgetAction::RefreshWeather)
            .expect_err("missing city");
        assert!(error.to_string().contains("no match"));
        let snapshot = weather(provider.poll_snapshot().expect("previous city"));
        assert_eq!(snapshot.location, "Istanbul, Turkey");
        assert_eq!(fetcher.calls().len(), 3);
    }

    #[test]
    fn missing_geocode_results_are_not_found() {
        let error = parse_geocoding("{\"generationtime_ms\":0.2}", "Nowhere").expect_err("missing");
        assert!(error.to_string().contains("Nowhere"));
    }

    #[test]
    fn geocode_label_includes_distinct_admin_area() {
        let place = parse_geocoding(GEOCODE_KADIKOY, "Kadıköy").expect("parse");
        assert_eq!(place.label, "Kadıköy, Istanbul, Turkey");
        assert_eq!(place.latitude, 40.991);
        assert_eq!(place.longitude, 29.027);
    }

    #[test]
    fn disk_cache_serves_snapshot_while_offline() {
        let dir = TempCache::new();
        let fetcher = SharedFixtures::online();
        let clock = ManualClock::new(EPOCH);
        let mut first =
            widget(coords(Some("Istanbul")), fetcher, clock.clone()).with_cache_dir(&dir.0);
        first.poll_snapshot().expect("seed disk");
        drop(first);

        let json_files: Vec<_> = fs::read_dir(&dir.0)
            .expect("read cache")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        assert_eq!(json_files.len(), 1);
        let saved: WeatherSnapshot =
            serde_json::from_str(&fs::read_to_string(&json_files[0]).expect("read"))
                .expect("saved snapshot");
        assert_eq!(saved.location, "Istanbul");

        let offline = SharedFixtures::online();
        offline.set_forecast(Err("offline".to_owned()));
        let mut second =
            widget(coords(Some("Istanbul")), offline.clone(), clock.clone()).with_cache_dir(&dir.0);
        let snapshot = weather(second.poll_snapshot().expect("disk hit"));
        assert_eq!(snapshot.temperature_c, 8.4);
        assert_eq!(offline.calls().len(), 0);

        clock.set(EPOCH + 900);
        let stale = weather(second.poll_snapshot().expect("stale disk fallback"));
        assert_eq!(stale.temperature_c, 8.4);
        assert_eq!(stale.updated_epoch_secs, EPOCH);
        assert_eq!(offline.calls().len(), 1);
    }

    #[test]
    fn corrupt_disk_cache_falls_through_to_network() {
        let dir = TempCache::new();
        let path = cache_path(
            &dir.0,
            &coords(Some("Istanbul")).normalized().expect("query"),
        );
        fs::write(&path, "{").expect("corrupt");

        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        )
        .with_cache_dir(&dir.0);
        let snapshot = weather(provider.poll_snapshot().expect("network replacement"));
        assert_eq!(snapshot.summary, "Overcast");
        assert_eq!(fetcher.calls().len(), 1);
        let replaced: WeatherSnapshot =
            serde_json::from_str(&fs::read_to_string(path).expect("rewritten")).expect("json");
        assert_eq!(replaced.summary, "Overcast");
    }

    #[test]
    fn city_name_cannot_escape_cache_directory() {
        let dir = TempCache::new();
        let query = WeatherQuery::City {
            name: "../etc/passwd".to_owned(),
        }
        .normalized()
        .expect("query");
        let path = cache_path(&dir.0, &query);
        assert_eq!(path.parent(), Some(dir.0.as_path()));
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("json"));
    }

    #[test]
    fn rejects_invalid_coordinates_and_blank_city() {
        let clock = ManualClock::new(EPOCH);
        let fetcher = SharedFixtures::online();
        let cases = [
            WeatherQuery::Coordinates {
                latitude: 120.0,
                longitude: 0.0,
                label: None,
            },
            WeatherQuery::Coordinates {
                latitude: f64::NAN,
                longitude: 0.0,
                label: None,
            },
            WeatherQuery::Coordinates {
                latitude: 0.0,
                longitude: 181.0,
                label: None,
            },
            WeatherQuery::City {
                name: "   ".to_owned(),
            },
            WeatherQuery::City {
                name: "a".repeat(MAX_CITY_CHARS + 1),
            },
        ];
        for query in cases {
            assert!(
                WeatherWidget::new(query, fetcher.clone(), clock.clone()).is_err(),
                "invalid query should be rejected before any request"
            );
        }
        assert_eq!(fetcher.calls().len(), 0);

        let blank_label = widget(coords(Some("   ")), fetcher, clock);
        match blank_label.query() {
            WeatherQuery::Coordinates { label, .. } => assert!(label.is_none()),
            WeatherQuery::City { .. } => panic!("coordinates query"),
        }
    }

    #[test]
    fn blank_coordinate_label_uses_formatted_point() {
        let fetcher = SharedFixtures::online();
        let mut provider = widget(coords(None), fetcher, ManualClock::new(EPOCH));
        let snapshot = weather(provider.poll_snapshot().expect("poll"));
        assert_eq!(snapshot.location, "41.0138, 28.9497");
    }

    #[test]
    fn percent_encodes_city_names() {
        assert_eq!(encode_query_component("A-z_0.~"), "A-z_0.~");
        assert_eq!(encode_query_component("New York"), "New%20York");
        assert_eq!(encode_query_component("a&b/c"), "a%26b%2Fc");
        assert_eq!(encode_query_component("İstanbul"), "%C4%B0stanbul");
        assert!(geocoding_url("New York").contains("name=New%20York"));
        assert!(forecast_url(-33.8688, 151.2093, 3).contains("latitude=-33.868800"));
        assert!(forecast_url(-33.8688, 151.2093, 3).contains("longitude=151.209300"));
    }

    #[test]
    fn forecast_day_count_is_clamped_in_the_request() {
        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        )
        .with_forecast_days(0);
        provider.poll_snapshot().expect("poll");
        assert!(fetcher.calls()[0].contains("forecast_days=1"));

        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        )
        .with_forecast_days(40);
        provider.poll_snapshot().expect("poll");
        assert!(fetcher.calls()[0].contains("forecast_days=16"));
    }

    #[test]
    fn daily_forecast_uses_the_shortest_array_and_skips_bad_rows() {
        let skipped = DailyBlock {
            time: vec!["2026-12-16".to_owned(), "2026-12-17".to_owned()],
            weather_code: vec![-1, 1],
            temperature_2m_max: vec![1.0, f32::NAN],
            temperature_2m_min: vec![0.0, 0.0],
        };
        assert_eq!(forecast_days(&skipped).len(), 0);

        let one_valid = DailyBlock {
            time: vec!["2026-12-16".to_owned(), "2026-12-17".to_owned()],
            weather_code: vec![-1, 1],
            temperature_2m_max: vec![1.0, 3.0],
            temperature_2m_min: vec![0.0, 2.0],
        };
        let days = forecast_days(&one_valid);
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].summary, "Mainly clear");

        let uneven = r#"{
            "current": {
                "temperature_2m": 1.0,
                "relative_humidity_2m": 10,
                "apparent_temperature": 0.5,
                "weather_code": 0,
                "wind_speed_10m": 1.0
            },
            "daily": {
                "time": ["2026-12-16", "2026-12-17", "2026-12-18"],
                "weather_code": [3, 61],
                "temperature_2m_max": [9.0, 8.0, 7.0],
                "temperature_2m_min": [1.0, 2.0, 0.0]
            }
        }"#;
        let snapshot = parse_forecast(uneven, "Test", EPOCH).expect("parse");
        assert_eq!(snapshot.forecast.len(), 2);
        assert_eq!(snapshot.forecast[1].date, "2026-12-17");
        assert_eq!(snapshot.forecast[1].summary, "Slight rain");
    }

    #[test]
    fn rejects_non_finite_temperature_and_out_of_range_code() {
        let error = require_finite(f32::NAN, "temperature_2m").expect_err("nan");
        assert!(error.to_string().contains("temperature_2m"));
        assert!(require_finite(f32::INFINITY, "wind_speed_10m").is_err());

        let body = r#"{
            "current": {
                "temperature_2m": 1,
                "relative_humidity_2m": 10,
                "apparent_temperature": 1,
                "weather_code": -5,
                "wind_speed_10m": 1
            },
            "daily": {"time": [], "weather_code": [], "temperature_2m_max": [], "temperature_2m_min": []}
        }"#;
        let error = parse_forecast(body, "Test", EPOCH).expect_err("code");
        assert!(error.to_string().contains("out of range"));
    }

    #[test]
    fn clamps_humidity_percent() {
        assert_eq!(humidity_pct(72.4), 72);
        assert_eq!(humidity_pct(72.5), 73);
        assert_eq!(humidity_pct(140.0), 100);
        assert_eq!(humidity_pct(-4.0), 0);
        assert_eq!(humidity_pct(f32::NAN), 0);
    }

    #[test]
    fn maps_wmo_weather_codes() {
        assert_eq!(weather_summary(0), "Clear sky");
        assert_eq!(weather_summary(45), "Fog");
        assert_eq!(weather_summary(95), "Thunderstorm");
        assert_eq!(weather_summary(99), "Thunderstorm with heavy hail");
        assert_eq!(weather_summary(123), "Unknown (123)");
    }

    #[test]
    fn rejects_unrelated_actions_without_fetching() {
        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        );
        let error = provider
            .handle_action(WidgetAction::ToggleMute)
            .expect_err("unsupported");
        assert!(error.to_string().contains("does not handle"));
        assert_eq!(fetcher.calls().len(), 0);
    }

    #[test]
    fn registry_poll_and_refresh() {
        let fetcher = SharedFixtures::online();
        let mut registry = WidgetRegistry::new();
        registry.register(Box::new(widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        )));
        let snapshot = weather(registry.poll(WidgetId::Weather).expect("poll"));
        assert_eq!(snapshot.summary, "Overcast");

        fetcher.set_forecast(Ok(FORECAST_CLEAR.to_owned()));
        registry
            .dispatch(WidgetId::Weather, WidgetAction::RefreshWeather)
            .expect("dispatch");
        let snapshot = weather(registry.poll(WidgetId::Weather).expect("refreshed"));
        assert_eq!(snapshot.summary, "Mainly clear");
    }

    #[test]
    fn stale_cache_is_not_fresh_when_clock_moves_backwards() {
        let snapshot = parse_forecast(FORECAST_OVERCAST, "Istanbul", EPOCH).expect("parse");
        assert!(cache_is_fresh(&snapshot, EPOCH + 10, 900));
        assert!(!cache_is_fresh(&snapshot, EPOCH - 1, 900));
        assert!(!cache_is_fresh(&snapshot, EPOCH, 0));
    }

    #[test]
    fn set_weather_city_action_switches_location_and_fetches_forecast() {
        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        );
        let initial = weather(provider.poll_snapshot().expect("initial poll"));
        assert_eq!(initial.location, "Istanbul");

        fetcher.set_geocode(Ok(r#"{
            "results": [{
                "name": "Yalova",
                "country": "Türkiye",
                "latitude": 40.6549,
                "longitude": 29.2842
            }]
        }"#
        .to_owned()));
        fetcher.set_forecast(Ok(FORECAST_CLEAR.to_owned()));

        provider
            .handle_action(WidgetAction::SetWeatherCity("  Yalova  ".to_owned()))
            .expect("switch city");

        let updated = weather(provider.poll_snapshot().expect("updated poll"));
        assert_eq!(updated.location, "Yalova, Türkiye");
        assert_eq!(updated.summary, "Mainly clear");
        assert!(
            fetcher
                .calls()
                .iter()
                .any(|u| u.starts_with(GEOCODING_ENDPOINT) && u.contains("name=Yalova"))
        );
        match provider.query() {
            WeatherQuery::City { name } => assert_eq!(name, "Yalova"),
            WeatherQuery::Coordinates { .. } => panic!("expected city query after SetWeatherCity"),
        }
    }

    #[test]
    fn set_weather_city_rejects_blank_name() {
        let fetcher = SharedFixtures::online();
        let mut provider = widget(
            coords(Some("Istanbul")),
            fetcher.clone(),
            ManualClock::new(EPOCH),
        );
        let err = provider
            .handle_action(WidgetAction::SetWeatherCity("   ".to_owned()))
            .expect_err("blank city");
        assert!(err.to_string().contains("empty"));
        assert!(matches!(provider.query(), WeatherQuery::Coordinates { .. }));
    }
}
