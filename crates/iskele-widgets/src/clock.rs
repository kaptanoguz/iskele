//! Clock, day progress, stopwatch, countdown, and Pomodoro focus backends.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). These providers are pure
//! time-domain logic: they never sleep, touch the network, or start an AI
//! client. Wall-clock and monotonic time both come from a [`TimeSource`], so
//! unit tests advance a [`ManualClock`] instead of waiting on the OS.
//!
//! # Clock display
//!
//! [`ClockWidget`] formats the source's local instant as Turkish civil text,
//! matching the canonical [`ClockSnapshot`](iskele_core::ClockSnapshot) in
//! `iskele-core`'s contract tests:
//!
//! - time: 24-hour `HH:MM` (`22:15`)
//! - date: unpadded day, abbreviated Turkish month, year (`16 Ara 2026`)
//! - weekday: full Turkish name (`Çarşamba`)
//!
//! The language is fixed so snapshots stay deterministic on any CI locale.
//! The instant itself follows [`WallTime::utc_offset_secs`].
//!
//! # Timers
//!
//! Stopwatch laps store the **cumulative** elapsed milliseconds at each press.
//! Countdown and focus remaining seconds use ceiling division, so a timer
//! shows its current second until that second has fully elapsed.
//! [`CountdownPause`](iskele_core::WidgetAction::CountdownPause) pauses a
//! running countdown and resumes a paused one that still has time left.
//!
//! Pomodoro work length comes from
//! [`FocusStartWorkSecs`](iskele_core::WidgetAction::FocusStartWorkSecs).
//! Short and long breaks come from [`FocusSchedule`] (5 min / 15 min, long
//! break every 4 completed work sessions, unless overridden). A finished work
//! phase starts the break immediately. A finished break returns to
//! [`FocusPhase::Idle`](iskele_core::FocusPhase::Idle) until the next start.
//! [`FocusStop`](iskele_core::WidgetAction::FocusStop) cancels the current
//! phase and keeps `completed_sessions` and the Do Not Disturb flag.

use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, TimeDelta, Timelike, Utc};
use iskele_core::{
    ClockSnapshot, CountdownSnapshot, DayProgressSnapshot, FocusPhase, FocusSnapshot, IskeleError,
    Result, StopwatchSnapshot, WidgetAction, WidgetId, WidgetProvider, WidgetSnapshot,
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// Wall-clock sample: Unix milliseconds plus the local offset east of UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallTime {
    /// Milliseconds since `1970-01-01T00:00:00Z`. Negative before the epoch.
    pub unix_millis: i64,
    /// Local offset east of UTC, in seconds. Turkey is `3 * 3600`.
    pub utc_offset_secs: i32,
}

/// Injectable wall clock and monotonic instant.
///
/// `monotonic_millis` must not go backwards in production. Widgets saturate
/// if a manual source jumps backwards, so elapsed time never underflows.
pub trait TimeSource: Send + Sync {
    /// Current civil instant and its UTC offset.
    fn wall_time(&self) -> WallTime;

    /// Monotonic milliseconds from an arbitrary origin.
    ///
    /// Independent of [`wall_time`](TimeSource::wall_time), so a wall-clock
    /// step does not move a running stopwatch.
    fn monotonic_millis(&self) -> u64;
}

/// Production clock: `chrono::Local` for civil time and a process-local `Instant`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl TimeSource for SystemClock {
    fn wall_time(&self) -> WallTime {
        let local = Local::now();
        WallTime {
            unix_millis: local.timestamp_millis(),
            utc_offset_secs: local.offset().local_minus_utc(),
        }
    }

    fn monotonic_millis(&self) -> u64 {
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        let origin = ORIGIN.get_or_init(Instant::now);
        u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[derive(Debug)]
struct ManualInstant {
    unix_millis: i64,
    monotonic_millis: u64,
    utc_offset_secs: i32,
}

/// Controllable clock for tests and for wiring several widgets to one timeline.
///
/// Clones share the same instant (`Arc`). Monotonic time starts at `0`.
#[derive(Debug, Clone)]
pub struct ManualClock {
    inner: Arc<Mutex<ManualInstant>>,
}

impl ManualClock {
    /// `utc_offset_secs` is seconds east of UTC.
    #[must_use]
    pub fn new(unix_millis: i64, utc_offset_secs: i32) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ManualInstant {
                unix_millis,
                monotonic_millis: 0,
                utc_offset_secs,
            })),
        }
    }

    /// Replace the wall clock without moving monotonic time.
    pub fn set_unix_millis(&self, unix_millis: i64) {
        self.lock().unix_millis = unix_millis;
    }

    /// Replace monotonic time without moving the wall clock.
    pub fn set_monotonic_millis(&self, monotonic_millis: u64) {
        self.lock().monotonic_millis = monotonic_millis;
    }

    /// Replace the local offset, in seconds east of UTC.
    pub fn set_utc_offset_secs(&self, utc_offset_secs: i32) {
        self.lock().utc_offset_secs = utc_offset_secs;
    }

    /// Move wall-clock and monotonic time forward by the same duration.
    ///
    /// Each timeline saturates at its integer maximum instead of wrapping.
    pub fn advance_millis(&self, delta_millis: u64) {
        let mut instant = self.lock();
        let delta_unix = i64::try_from(delta_millis).unwrap_or(i64::MAX);
        instant.unix_millis = instant.unix_millis.saturating_add(delta_unix);
        instant.monotonic_millis = instant.monotonic_millis.saturating_add(delta_millis);
    }

    /// Move only monotonic time, leaving the wall clock in place.
    pub fn advance_monotonic_millis(&self, delta_millis: u64) {
        let mut instant = self.lock();
        instant.monotonic_millis = instant.monotonic_millis.saturating_add(delta_millis);
    }

    fn lock(&self) -> MutexGuard<'_, ManualInstant> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl TimeSource for ManualClock {
    fn wall_time(&self) -> WallTime {
        let instant = self.lock();
        WallTime {
            unix_millis: instant.unix_millis,
            utc_offset_secs: instant.utc_offset_secs,
        }
    }

    fn monotonic_millis(&self) -> u64 {
        self.lock().monotonic_millis
    }
}

fn fixed_offset(offset_secs: i32) -> FixedOffset {
    let clamped = offset_secs.clamp(-86_399, 86_399);
    FixedOffset::east_opt(offset_secs)
        .or_else(|| FixedOffset::east_opt(clamped))
        .or_else(|| FixedOffset::east_opt(0))
        .unwrap_or_else(|| {
            // UTC is inside chrono's accepted offset range.
            FixedOffset::east_opt(0).expect("UTC offset is valid")
        })
}

fn local_datetime(wall: WallTime) -> DateTime<FixedOffset> {
    let offset = fixed_offset(wall.utc_offset_secs);
    let secs = wall.unix_millis.div_euclid(1000);
    let sub_millis = wall.unix_millis.rem_euclid(1000);
    let nanos = u32::try_from(sub_millis).unwrap_or(0) * 1_000_000;
    let utc = DateTime::from_timestamp(secs, nanos).unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    utc.with_timezone(&offset)
}

fn turkish_weekday(day: chrono::Weekday) -> &'static str {
    const NAMES: [&str; 7] = [
        "Pazartesi",
        "Salı",
        "Çarşamba",
        "Perşembe",
        "Cuma",
        "Cumartesi",
        "Pazar",
    ];
    let index = usize::try_from(day.num_days_from_monday()).unwrap_or(0);
    NAMES.get(index).copied().unwrap_or("Pazartesi")
}

fn turkish_month(month0: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara",
    ];
    let index = usize::try_from(month0).unwrap_or(usize::MAX);
    NAMES.get(index).copied().unwrap_or("Oca")
}

fn format_clock(dt: &DateTime<FixedOffset>) -> (String, String, String) {
    let formatted_time = format!("{:02}:{:02}", dt.hour(), dt.minute());
    let formatted_date = format!("{} {} {}", dt.day(), turkish_month(dt.month0()), dt.year());
    let weekday = turkish_weekday(dt.weekday()).to_owned();
    (formatted_time, formatted_date, weekday)
}

fn epoch_secs(unix_millis: i64) -> i64 {
    unix_millis.div_euclid(1000)
}

fn midnight(date: NaiveDate, offset: FixedOffset) -> Option<DateTime<FixedOffset>> {
    date.and_hms_opt(0, 0, 0)?
        .and_local_timezone(offset)
        .single()
}

fn next_midnight(
    date: NaiveDate,
    offset: FixedOffset,
    start: DateTime<FixedOffset>,
) -> DateTime<FixedOffset> {
    date.succ_opt()
        .and_then(|next_date| midnight(next_date, offset))
        .or_else(|| start.checked_add_signed(TimeDelta::hours(24)))
        .unwrap_or(start)
}

fn january_first(year: i32, offset: FixedOffset) -> Option<DateTime<FixedOffset>> {
    let date = NaiveDate::from_ymd_opt(year, 1, 1)?;
    midnight(date, offset)
}

fn unit_ratio(elapsed_ms: i64, span_ms: i64) -> f32 {
    if span_ms <= 0 {
        return 1.0;
    }
    let elapsed = elapsed_ms.clamp(0, span_ms);
    let ratio = (elapsed as f32) / (span_ms as f32);
    ratio.clamp(0.0, 1.0)
}

fn day_progress_snapshot(dt: DateTime<FixedOffset>) -> DayProgressSnapshot {
    let offset = *dt.offset();
    let date = dt.date_naive();
    let Some(start) = midnight(date, offset) else {
        return DayProgressSnapshot {
            day_progress_ratio: 0.0,
            year_progress_ratio: 0.0,
            remaining_day_minutes: 0,
        };
    };
    let next = next_midnight(date, offset, start);
    let elapsed_ms = (dt - start).num_milliseconds();
    let span_ms = (next - start).num_milliseconds();
    let day_progress_ratio = unit_ratio(elapsed_ms, span_ms);
    let remaining_secs = (next - dt).num_seconds().max(0);
    let remaining_day_minutes = u32::try_from(remaining_secs / 60).unwrap_or(u32::MAX);

    let year_progress_ratio = match (
        january_first(date.year(), offset),
        january_first(date.year().saturating_add(1), offset),
    ) {
        (Some(year_start), Some(next_year)) if next_year > year_start => {
            let year_elapsed_ms = (dt - year_start).num_milliseconds();
            let year_span_ms = (next_year - year_start).num_milliseconds();
            unit_ratio(year_elapsed_ms, year_span_ms)
        }
        (Some(year_start), _) if dt < year_start => 0.0,
        _ => 1.0,
    };

    DayProgressSnapshot {
        day_progress_ratio,
        year_progress_ratio,
        remaining_day_minutes,
    }
}

fn unsupported_action(widget: &str, action: &WidgetAction) -> IskeleError {
    IskeleError::Widget(format!("{widget} does not support {action:?}"))
}

fn ceil_secs(millis: u64) -> u64 {
    millis.div_ceil(1000)
}

/// Local time, date, weekday, and Unix epoch.
#[derive(Debug, Clone)]
pub struct ClockWidget<C> {
    clock: C,
}

impl<C: TimeSource> ClockWidget<C> {
    #[must_use]
    pub fn new(clock: C) -> Self {
        Self { clock }
    }
}

impl<C: TimeSource> WidgetProvider for ClockWidget<C> {
    fn id(&self) -> WidgetId {
        WidgetId::Clock
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let wall = self.clock.wall_time();
        let dt = local_datetime(wall);
        let (formatted_time, formatted_date, weekday) = format_clock(&dt);
        Ok(WidgetSnapshot::Clock(ClockSnapshot {
            formatted_time,
            formatted_date,
            weekday,
            epoch_secs: epoch_secs(wall.unix_millis),
        }))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        Err(unsupported_action("clock", &action))
    }
}

/// Local day and year progress.
///
/// Ratios are `0.0` at the start of the local day or year and approach `1.0`
/// at the following midnight or 1 January. `remaining_day_minutes` is the
/// number of whole minutes until the next local midnight.
///
/// The current UTC offset is applied across the whole day and year. Days that
/// gain or lose an hour because of daylight-saving time are treated as 24h.
#[derive(Debug, Clone)]
pub struct DayProgressWidget<C> {
    clock: C,
}

impl<C: TimeSource> DayProgressWidget<C> {
    #[must_use]
    pub fn new(clock: C) -> Self {
        Self { clock }
    }
}

impl<C: TimeSource> WidgetProvider for DayProgressWidget<C> {
    fn id(&self) -> WidgetId {
        WidgetId::DayProgress
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let dt = local_datetime(self.clock.wall_time());
        Ok(WidgetSnapshot::DayProgress(day_progress_snapshot(dt)))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        Err(unsupported_action("day progress", &action))
    }
}

#[derive(Debug, Clone, Default)]
struct StopwatchState {
    running: bool,
    accumulated_ms: u64,
    segment_started_ms: u64,
    laps_ms: Vec<u64>,
}

impl StopwatchState {
    fn elapsed_ms(&self, now_ms: u64) -> u64 {
        if self.running {
            self.accumulated_ms
                .saturating_add(now_ms.saturating_sub(self.segment_started_ms))
        } else {
            self.accumulated_ms
        }
    }

    fn toggle(&mut self, now_ms: u64) {
        if self.running {
            self.accumulated_ms = self.elapsed_ms(now_ms);
            self.running = false;
        } else {
            self.segment_started_ms = now_ms;
            self.running = true;
        }
    }

    /// Record the cumulative elapsed time. A stopwatch that has never started
    /// ignores the press.
    fn lap(&mut self, now_ms: u64) {
        let started = self.running || self.accumulated_ms > 0 || !self.laps_ms.is_empty();
        if !started {
            return;
        }
        self.laps_ms.push(self.elapsed_ms(now_ms));
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn snapshot(&self, now_ms: u64) -> StopwatchSnapshot {
        StopwatchSnapshot {
            running: self.running,
            elapsed_ms: self.elapsed_ms(now_ms),
            laps_ms: self.laps_ms.clone(),
        }
    }
}

/// Stopwatch with start/pause, cumulative laps, and reset.
#[derive(Debug, Clone)]
pub struct StopwatchWidget<C> {
    clock: C,
    state: StopwatchState,
}

impl<C: TimeSource> StopwatchWidget<C> {
    #[must_use]
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            state: StopwatchState::default(),
        }
    }
}

impl<C: TimeSource> WidgetProvider for StopwatchWidget<C> {
    fn id(&self) -> WidgetId {
        WidgetId::Stopwatch
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let now_ms = self.clock.monotonic_millis();
        Ok(WidgetSnapshot::Stopwatch(self.state.snapshot(now_ms)))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        let now_ms = self.clock.monotonic_millis();
        match action {
            WidgetAction::StopwatchStartPause => self.state.toggle(now_ms),
            WidgetAction::StopwatchLap => self.state.lap(now_ms),
            WidgetAction::StopwatchReset => self.state.reset(),
            other => return Err(unsupported_action("stopwatch", &other)),
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
struct CountdownState {
    running: bool,
    total_secs: u64,
    /// Remaining milliseconds at `segment_started_ms` while running, or the
    /// frozen remainder while paused.
    remaining_ms: u64,
    segment_started_ms: u64,
}

impl CountdownState {
    fn live_remaining_ms(&self, now_ms: u64) -> u64 {
        if self.running {
            let elapsed = now_ms.saturating_sub(self.segment_started_ms);
            self.remaining_ms.saturating_sub(elapsed)
        } else {
            self.remaining_ms
        }
    }

    fn sync(&mut self, now_ms: u64) {
        if self.running && self.live_remaining_ms(now_ms) == 0 {
            self.remaining_ms = 0;
            self.running = false;
        }
    }

    fn start(&mut self, total_secs: u64, now_ms: u64) {
        self.total_secs = total_secs;
        self.remaining_ms = total_secs.saturating_mul(1000);
        self.segment_started_ms = now_ms;
        self.running = self.remaining_ms > 0;
    }

    fn pause_or_resume(&mut self, now_ms: u64) {
        if self.running {
            self.remaining_ms = self.live_remaining_ms(now_ms);
            self.running = false;
            return;
        }
        if self.remaining_ms > 0 {
            self.segment_started_ms = now_ms;
            self.running = true;
        }
    }

    fn reset(&mut self) {
        self.running = false;
        self.remaining_ms = self.total_secs.saturating_mul(1000);
    }

    fn snapshot(&self, now_ms: u64) -> CountdownSnapshot {
        CountdownSnapshot {
            running: self.running,
            total_secs: self.total_secs,
            remaining_secs: ceil_secs(self.live_remaining_ms(now_ms)),
        }
    }
}

/// Countdown timer.
///
/// [`WidgetAction::CountdownPause`] pauses while running and resumes while
/// paused with time remaining. [`WidgetAction::CountdownReset`] restores
/// `remaining_secs` to `total_secs` and leaves the timer stopped.
/// [`WidgetAction::CountdownStartSecs`] replaces the current countdown, and a
/// duration of `0` leaves it idle.
#[derive(Debug, Clone)]
pub struct CountdownWidget<C> {
    clock: C,
    state: CountdownState,
}

impl<C: TimeSource> CountdownWidget<C> {
    #[must_use]
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            state: CountdownState::default(),
        }
    }
}

impl<C: TimeSource> WidgetProvider for CountdownWidget<C> {
    fn id(&self) -> WidgetId {
        WidgetId::Countdown
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let now_ms = self.clock.monotonic_millis();
        self.state.sync(now_ms);
        Ok(WidgetSnapshot::Countdown(self.state.snapshot(now_ms)))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        let now_ms = self.clock.monotonic_millis();
        match action {
            WidgetAction::CountdownStartSecs(total_secs) => self.state.start(total_secs, now_ms),
            WidgetAction::CountdownPause => self.state.pause_or_resume(now_ms),
            WidgetAction::CountdownReset => self.state.reset(),
            other => return Err(unsupported_action("countdown", &other)),
        }
        Ok(())
    }
}

/// Break lengths for a Pomodoro cycle.
///
/// `sessions_before_long_break == 0` disables long breaks: every completed
/// work phase is followed by `short_break_secs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusSchedule {
    pub short_break_secs: u64,
    pub long_break_secs: u64,
    pub sessions_before_long_break: u32,
}

impl Default for FocusSchedule {
    fn default() -> Self {
        Self {
            short_break_secs: 5 * 60,
            long_break_secs: 15 * 60,
            sessions_before_long_break: 4,
        }
    }
}

#[derive(Debug, Clone)]
struct FocusState {
    phase: FocusPhase,
    phase_duration_secs: u64,
    phase_started_ms: u64,
    dnd_active: bool,
    completed_sessions: u32,
    schedule: FocusSchedule,
}

impl FocusState {
    fn new(schedule: FocusSchedule) -> Self {
        Self {
            phase: FocusPhase::Idle,
            phase_duration_secs: 0,
            phase_started_ms: 0,
            dnd_active: false,
            completed_sessions: 0,
            schedule,
        }
    }

    fn sync(&mut self, now_ms: u64) {
        // Work ends in a break, and that break ends in idle: at most two hops.
        for _ in 0..2 {
            if self.phase == FocusPhase::Idle {
                return;
            }
            let elapsed_ms = now_ms.saturating_sub(self.phase_started_ms);
            let duration_ms = self.phase_duration_secs.saturating_mul(1000);
            if elapsed_ms < duration_ms {
                return;
            }
            let completed_at = self.phase_started_ms.saturating_add(duration_ms);
            match self.phase {
                FocusPhase::Work => {
                    self.completed_sessions = self.completed_sessions.saturating_add(1);
                    let (phase, duration_secs) = self.break_after_completed_work();
                    self.phase = phase;
                    self.phase_duration_secs = duration_secs;
                    self.phase_started_ms = completed_at;
                }
                FocusPhase::ShortBreak | FocusPhase::LongBreak => {
                    self.phase = FocusPhase::Idle;
                    self.phase_duration_secs = 0;
                    self.phase_started_ms = completed_at;
                    return;
                }
                FocusPhase::Idle => return,
            }
        }
    }

    fn break_after_completed_work(&self) -> (FocusPhase, u64) {
        let every = self.schedule.sessions_before_long_break;
        let long_break = every > 0 && self.completed_sessions % every == 0;
        if long_break {
            (FocusPhase::LongBreak, self.schedule.long_break_secs)
        } else {
            (FocusPhase::ShortBreak, self.schedule.short_break_secs)
        }
    }

    fn begin_work(&mut self, work_secs: u64, now_ms: u64) {
        self.phase = FocusPhase::Work;
        self.phase_duration_secs = work_secs;
        self.phase_started_ms = now_ms;
    }

    fn stop(&mut self) {
        self.phase = FocusPhase::Idle;
        self.phase_duration_secs = 0;
    }

    fn remaining_secs(&self, now_ms: u64) -> u64 {
        if self.phase == FocusPhase::Idle {
            return 0;
        }
        let elapsed_ms = now_ms.saturating_sub(self.phase_started_ms);
        let duration_ms = self.phase_duration_secs.saturating_mul(1000);
        ceil_secs(duration_ms.saturating_sub(elapsed_ms))
    }

    fn snapshot(&self, now_ms: u64) -> FocusSnapshot {
        FocusSnapshot {
            phase: self.phase,
            remaining_secs: self.remaining_secs(now_ms),
            dnd_active: self.dnd_active,
            completed_sessions: self.completed_sessions,
        }
    }
}

/// Pomodoro focus timer with an in-widget Do Not Disturb flag.
///
/// The flag only records the user's request. Applying it to the desktop
/// session belongs to a later integration crate.
#[derive(Debug, Clone)]
pub struct FocusWidget<C> {
    clock: C,
    state: FocusState,
}

impl<C: TimeSource> FocusWidget<C> {
    #[must_use]
    pub fn new(clock: C) -> Self {
        Self::with_schedule(clock, FocusSchedule::default())
    }

    #[must_use]
    pub fn with_schedule(clock: C, schedule: FocusSchedule) -> Self {
        Self {
            clock,
            state: FocusState::new(schedule),
        }
    }
}

impl<C: TimeSource> WidgetProvider for FocusWidget<C> {
    fn id(&self) -> WidgetId {
        WidgetId::Focus
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let now_ms = self.clock.monotonic_millis();
        self.state.sync(now_ms);
        Ok(WidgetSnapshot::Focus(self.state.snapshot(now_ms)))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        if matches!(action, WidgetAction::FocusStartWorkSecs(0)) {
            return Err(IskeleError::Widget(
                "focus work duration must be greater than zero".to_owned(),
            ));
        }
        let now_ms = self.clock.monotonic_millis();
        match action {
            WidgetAction::FocusStartWorkSecs(work_secs) => {
                self.state.sync(now_ms);
                self.state.begin_work(work_secs, now_ms);
            }
            WidgetAction::FocusStop => {
                self.state.sync(now_ms);
                self.state.stop();
            }
            WidgetAction::ToggleDnd => {
                self.state.sync(now_ms);
                self.state.dnd_active = !self.state.dnd_active;
            }
            other => return Err(unsupported_action("focus", &other)),
        }
        Ok(())
    }
}

/// Register clock, day progress, stopwatch, countdown, and focus providers.
///
/// `clock` is cloned once per provider. A [`ManualClock`] clone shares its
/// timeline; a [`SystemClock`] clone reads the same system time.
pub fn register_time_widgets<C>(registry: &mut crate::WidgetRegistry, clock: C)
where
    C: TimeSource + Clone + 'static,
{
    registry.register(Box::new(ClockWidget::new(clock.clone())));
    registry.register(Box::new(DayProgressWidget::new(clock.clone())));
    registry.register(Box::new(StopwatchWidget::new(clock.clone())));
    registry.register(Box::new(CountdownWidget::new(clock.clone())));
    registry.register(Box::new(FocusWidget::new(clock)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    const CONTRACT_EPOCH_MILLIS: i64 = 1_797_448_500_000;
    const TURKEY_OFFSET_SECS: i32 = 3 * 60 * 60;

    fn assert_ratio_near(actual: f32, expected: f32) {
        let delta = (actual - expected).abs();
        assert!(
            delta < 0.000_1,
            "ratio {actual} differs from {expected} by {delta}"
        );
    }

    fn assert_unit_ratio(ratio: f32) {
        assert!(
            (0.0..=1.0).contains(&ratio),
            "ratio {ratio} is outside 0..=1"
        );
    }

    fn unix_millis(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        offset_secs: i32,
    ) -> i64 {
        let offset = FixedOffset::east_opt(offset_secs).expect("test offset");
        let naive = NaiveDate::from_ymd_opt(year, month, day)
            .expect("test date")
            .and_hms_opt(hour, minute, second)
            .expect("test time");
        naive
            .and_local_timezone(offset)
            .single()
            .expect("test instant")
            .timestamp_millis()
    }

    fn clock_of(widget: &mut impl WidgetProvider) -> ClockSnapshot {
        match widget.poll_snapshot().expect("clock poll") {
            WidgetSnapshot::Clock(snapshot) => snapshot,
            other => panic!("expected clock snapshot, got {other:?}"),
        }
    }

    fn day_of(widget: &mut impl WidgetProvider) -> DayProgressSnapshot {
        match widget.poll_snapshot().expect("day progress poll") {
            WidgetSnapshot::DayProgress(snapshot) => snapshot,
            other => panic!("expected day progress snapshot, got {other:?}"),
        }
    }

    fn stopwatch_of(widget: &mut impl WidgetProvider) -> StopwatchSnapshot {
        match widget.poll_snapshot().expect("stopwatch poll") {
            WidgetSnapshot::Stopwatch(snapshot) => snapshot,
            other => panic!("expected stopwatch snapshot, got {other:?}"),
        }
    }

    fn countdown_of(widget: &mut impl WidgetProvider) -> CountdownSnapshot {
        match widget.poll_snapshot().expect("countdown poll") {
            WidgetSnapshot::Countdown(snapshot) => snapshot,
            other => panic!("expected countdown snapshot, got {other:?}"),
        }
    }

    fn focus_of(widget: &mut impl WidgetProvider) -> FocusSnapshot {
        match widget.poll_snapshot().expect("focus poll") {
            WidgetSnapshot::Focus(snapshot) => snapshot,
            other => panic!("expected focus snapshot, got {other:?}"),
        }
    }

    fn fast_schedule() -> FocusSchedule {
        FocusSchedule {
            short_break_secs: 5,
            long_break_secs: 7,
            sessions_before_long_break: 2,
        }
    }

    #[test]
    fn clock_formats_contract_example_in_turkey_offset() {
        let clock = ManualClock::new(CONTRACT_EPOCH_MILLIS, TURKEY_OFFSET_SECS);
        let mut widget = ClockWidget::new(clock);
        assert_eq!(widget.id(), WidgetId::Clock);
        assert_eq!(
            clock_of(&mut widget),
            ClockSnapshot {
                formatted_time: "22:15".to_owned(),
                formatted_date: "16 Ara 2026".to_owned(),
                weekday: "Çarşamba".to_owned(),
                epoch_secs: 1_797_448_500,
            }
        );
    }

    #[test]
    fn clock_formats_utc_monday_august_and_midnight_crossing() {
        let utc = ManualClock::new(0, 0);
        let mut widget = ClockWidget::new(utc.clone());
        assert_eq!(
            clock_of(&mut widget),
            ClockSnapshot {
                formatted_time: "00:00".to_owned(),
                formatted_date: "1 Oca 1970".to_owned(),
                weekday: "Perşembe".to_owned(),
                epoch_secs: 0,
            }
        );

        utc.set_unix_millis(unix_millis(2026, 8, 9, 1, 5, 59, 0));
        let morning = clock_of(&mut widget);
        assert_eq!(morning.formatted_time, "01:05");
        assert_eq!(morning.formatted_date, "9 Ağu 2026");
        assert_eq!(morning.weekday, "Pazar");

        utc.set_unix_millis(unix_millis(2026, 12, 14, 0, 0, 0, 0));
        assert_eq!(clock_of(&mut widget).weekday, "Pazartesi");

        let crossed = ManualClock::new(CONTRACT_EPOCH_MILLIS, 5 * 60 * 60);
        let mut shifted = ClockWidget::new(crossed);
        let snapshot = clock_of(&mut shifted);
        assert_eq!(snapshot.formatted_time, "00:15");
        assert_eq!(snapshot.formatted_date, "17 Ara 2026");
        assert_eq!(snapshot.weekday, "Perşembe");
        assert_eq!(snapshot.epoch_secs, 1_797_448_500);
    }

    #[test]
    fn clock_formats_pre_epoch_and_ignores_monotonic_time() {
        let clock = ManualClock::new(-1_000, 0);
        clock.advance_monotonic_millis(50_000);
        let mut widget = ClockWidget::new(clock);
        assert_eq!(
            clock_of(&mut widget),
            ClockSnapshot {
                formatted_time: "23:59".to_owned(),
                formatted_date: "31 Ara 1969".to_owned(),
                weekday: "Çarşamba".to_owned(),
                epoch_secs: -1,
            }
        );
    }

    #[test]
    fn clock_and_day_progress_reject_actions() {
        let clock = ManualClock::new(0, 0);
        let mut clock_widget = ClockWidget::new(clock.clone());
        let mut day_widget = DayProgressWidget::new(clock);
        let clock_err = clock_widget
            .handle_action(WidgetAction::RefreshWeather)
            .expect_err("clock has no actions");
        assert!(clock_err.to_string().contains("clock"));
        let day_err = day_widget
            .handle_action(WidgetAction::ToggleDnd)
            .expect_err("day progress has no actions");
        assert!(day_err.to_string().contains("day progress"));
    }

    #[test]
    fn day_progress_midnight_noon_and_last_minute() {
        let clock = ManualClock::new(
            unix_millis(2026, 6, 15, 0, 0, 0, TURKEY_OFFSET_SECS),
            TURKEY_OFFSET_SECS,
        );
        let mut widget = DayProgressWidget::new(clock.clone());
        assert_eq!(widget.id(), WidgetId::DayProgress);
        let midnight = day_of(&mut widget);
        assert_ratio_near(midnight.day_progress_ratio, 0.0);
        assert_eq!(midnight.remaining_day_minutes, 24 * 60);

        clock.set_unix_millis(unix_millis(2026, 6, 15, 12, 0, 0, TURKEY_OFFSET_SECS));
        let noon = day_of(&mut widget);
        assert_ratio_near(noon.day_progress_ratio, 0.5);
        assert_eq!(noon.remaining_day_minutes, 12 * 60);

        clock.set_unix_millis(unix_millis(2026, 6, 15, 23, 0, 0, TURKEY_OFFSET_SECS));
        assert_eq!(day_of(&mut widget).remaining_day_minutes, 60);

        clock.set_unix_millis(unix_millis(2026, 6, 15, 23, 59, 0, TURKEY_OFFSET_SECS));
        assert_eq!(day_of(&mut widget).remaining_day_minutes, 1);

        clock.set_unix_millis(unix_millis(2026, 6, 15, 23, 59, 30, TURKEY_OFFSET_SECS));
        let last = day_of(&mut widget);
        assert_eq!(last.remaining_day_minutes, 0);
        assert!(last.day_progress_ratio < 1.0);
        assert_unit_ratio(last.day_progress_ratio);
        assert_unit_ratio(last.year_progress_ratio);
    }

    #[test]
    fn day_progress_contract_instant_and_leap_year() {
        let offset = TURKEY_OFFSET_SECS;
        let clock = ManualClock::new(CONTRACT_EPOCH_MILLIS, offset);
        let mut widget = DayProgressWidget::new(clock.clone());
        let progress = day_of(&mut widget);
        let day_elapsed_ms = (22 * 3_600 + 15 * 60) * 1_000;
        let day_span_ms = 86_400 * 1_000;
        assert_ratio_near(
            progress.day_progress_ratio,
            (day_elapsed_ms as f32) / (day_span_ms as f32),
        );
        assert_eq!(progress.remaining_day_minutes, 105);
        // 16 December is day 350 of a common year, so 349 midnights have passed.
        let year_elapsed_ms = 349_i64 * day_span_ms + i64::from(day_elapsed_ms);
        let year_span_ms = 365_i64 * day_span_ms;
        assert_ratio_near(
            progress.year_progress_ratio,
            (year_elapsed_ms as f32) / (year_span_ms as f32),
        );

        clock.set_unix_millis(unix_millis(2026, 1, 15, 0, 0, 0, offset));
        let common_january = day_of(&mut widget).year_progress_ratio;
        clock.set_unix_millis(unix_millis(2024, 1, 15, 0, 0, 0, offset));
        let leap_january = day_of(&mut widget).year_progress_ratio;
        assert!(
            leap_january < common_january,
            "leap January should be behind a 365-day year: {leap_january} vs {common_january}"
        );

        clock.set_unix_millis(unix_millis(2024, 12, 16, 22, 15, 0, offset));
        let leap_december = day_of(&mut widget).year_progress_ratio;
        clock.set_unix_millis(CONTRACT_EPOCH_MILLIS);
        let common_december = day_of(&mut widget).year_progress_ratio;
        assert!(
            leap_december > common_december,
            "after 29 February a leap year is ahead: {leap_december} vs {common_december}"
        );
    }

    #[test]
    fn day_progress_new_year_is_zero_and_ignores_monotonic_time() {
        let offset = 0;
        let clock = ManualClock::new(unix_millis(2026, 1, 1, 0, 0, 0, offset), offset);
        clock.advance_monotonic_millis(9_000);
        let mut widget = DayProgressWidget::new(clock.clone());
        let new_year = day_of(&mut widget);
        assert_ratio_near(new_year.day_progress_ratio, 0.0);
        assert_ratio_near(new_year.year_progress_ratio, 0.0);
        assert_eq!(new_year.remaining_day_minutes, 1_440);

        clock.set_unix_millis(unix_millis(2025, 12, 31, 23, 59, 59, offset));
        let finale = day_of(&mut widget);
        assert_eq!(finale.remaining_day_minutes, 0);
        assert!(finale.year_progress_ratio < 1.0);
        assert_unit_ratio(finale.day_progress_ratio);
    }

    #[test]
    fn stopwatch_start_pause_lap_reset_and_ignores_wall_clock() {
        let clock = ManualClock::new(CONTRACT_EPOCH_MILLIS, 0);
        let mut widget = StopwatchWidget::new(clock.clone());
        assert_eq!(widget.id(), WidgetId::Stopwatch);
        assert_eq!(
            stopwatch_of(&mut widget),
            StopwatchSnapshot {
                running: false,
                elapsed_ms: 0,
                laps_ms: Vec::new(),
            }
        );

        widget
            .handle_action(WidgetAction::StopwatchLap)
            .expect("lap before start");
        assert_eq!(stopwatch_of(&mut widget).laps_ms, Vec::<u64>::new());

        widget
            .handle_action(WidgetAction::StopwatchStartPause)
            .expect("start");
        clock.advance_monotonic_millis(1_500);
        clock.set_unix_millis(0);
        let running = stopwatch_of(&mut widget);
        assert!(running.running);
        assert_eq!(running.elapsed_ms, 1_500);

        widget
            .handle_action(WidgetAction::StopwatchLap)
            .expect("lap");
        clock.advance_monotonic_millis(500);
        widget
            .handle_action(WidgetAction::StopwatchStartPause)
            .expect("pause");
        clock.advance_monotonic_millis(5_000);
        let paused = stopwatch_of(&mut widget);
        assert!(!paused.running);
        assert_eq!(paused.elapsed_ms, 2_000);
        assert_eq!(paused.laps_ms, vec![1_500]);

        widget
            .handle_action(WidgetAction::StopwatchLap)
            .expect("lap while paused");
        widget
            .handle_action(WidgetAction::StopwatchStartPause)
            .expect("resume");
        clock.advance_monotonic_millis(250);
        let resumed = stopwatch_of(&mut widget);
        assert!(resumed.running);
        assert_eq!(resumed.elapsed_ms, 2_250);
        assert_eq!(resumed.laps_ms, vec![1_500, 2_000]);

        clock.set_monotonic_millis(0);
        let rewound = stopwatch_of(&mut widget);
        assert_eq!(rewound.elapsed_ms, 2_000);

        widget
            .handle_action(WidgetAction::StopwatchReset)
            .expect("reset");
        assert_eq!(
            stopwatch_of(&mut widget),
            StopwatchSnapshot {
                running: false,
                elapsed_ms: 0,
                laps_ms: Vec::new(),
            }
        );
    }

    #[test]
    fn countdown_runs_pauses_resumes_completes_and_resets() {
        let clock = ManualClock::new(0, 0);
        let mut widget = CountdownWidget::new(clock.clone());
        assert_eq!(widget.id(), WidgetId::Countdown);

        widget
            .handle_action(WidgetAction::CountdownStartSecs(10))
            .expect("start");
        assert_eq!(
            countdown_of(&mut widget),
            CountdownSnapshot {
                running: true,
                total_secs: 10,
                remaining_secs: 10,
            }
        );

        clock.advance_monotonic_millis(999);
        assert_eq!(countdown_of(&mut widget).remaining_secs, 10);
        clock.advance_monotonic_millis(1);
        assert_eq!(countdown_of(&mut widget).remaining_secs, 9);

        widget
            .handle_action(WidgetAction::CountdownPause)
            .expect("pause");
        clock.advance_monotonic_millis(5_000);
        let paused = countdown_of(&mut widget);
        assert!(!paused.running);
        assert_eq!(paused.remaining_secs, 9);

        widget
            .handle_action(WidgetAction::CountdownPause)
            .expect("resume");
        clock.advance_monotonic_millis(9_000);
        let done = countdown_of(&mut widget);
        assert!(!done.running);
        assert_eq!(done.remaining_secs, 0);
        assert_eq!(done.total_secs, 10);

        clock.advance_monotonic_millis(1_000);
        assert_eq!(countdown_of(&mut widget).remaining_secs, 0);
        widget
            .handle_action(WidgetAction::CountdownPause)
            .expect("pause after completion is a no-op");
        assert!(!countdown_of(&mut widget).running);

        widget
            .handle_action(WidgetAction::CountdownReset)
            .expect("reset");
        let restored = countdown_of(&mut widget);
        assert!(!restored.running);
        assert_eq!(restored.total_secs, 10);
        assert_eq!(restored.remaining_secs, 10);

        widget
            .handle_action(WidgetAction::CountdownStartSecs(0))
            .expect("zero start");
        let idle = countdown_of(&mut widget);
        assert!(!idle.running);
        assert_eq!(idle.total_secs, 0);
        assert_eq!(idle.remaining_secs, 0);

        let err = widget
            .handle_action(WidgetAction::StopwatchReset)
            .expect_err("foreign action");
        assert!(err.to_string().contains("countdown"));
    }

    #[test]
    fn focus_cycles_short_and_long_breaks() {
        let clock = ManualClock::new(0, 0);
        let mut widget = FocusWidget::with_schedule(clock.clone(), fast_schedule());
        assert_eq!(widget.id(), WidgetId::Focus);
        assert_eq!(
            focus_of(&mut widget),
            FocusSnapshot {
                phase: FocusPhase::Idle,
                remaining_secs: 0,
                dnd_active: false,
                completed_sessions: 0,
            }
        );

        widget
            .handle_action(WidgetAction::FocusStartWorkSecs(10))
            .expect("start");
        widget
            .handle_action(WidgetAction::ToggleDnd)
            .expect("dnd on");
        clock.advance_monotonic_millis(1);
        let started = focus_of(&mut widget);
        assert_eq!(started.phase, FocusPhase::Work);
        assert_eq!(started.remaining_secs, 10);
        assert!(started.dnd_active);

        clock.advance_monotonic_millis(999);
        assert_eq!(focus_of(&mut widget).remaining_secs, 9);

        clock.advance_monotonic_millis(9_000);
        let short_break = focus_of(&mut widget);
        assert_eq!(short_break.phase, FocusPhase::ShortBreak);
        assert_eq!(short_break.remaining_secs, 5);
        assert_eq!(short_break.completed_sessions, 1);
        assert!(short_break.dnd_active);

        let again = focus_of(&mut widget);
        assert_eq!(again.completed_sessions, 1);
        assert_eq!(again.phase, FocusPhase::ShortBreak);

        clock.advance_monotonic_millis(5_000);
        let idle = focus_of(&mut widget);
        assert_eq!(idle.phase, FocusPhase::Idle);
        assert_eq!(idle.remaining_secs, 0);
        assert_eq!(idle.completed_sessions, 1);

        widget
            .handle_action(WidgetAction::FocusStartWorkSecs(10))
            .expect("second work");
        clock.advance_monotonic_millis(10_000);
        let long_break = focus_of(&mut widget);
        assert_eq!(long_break.phase, FocusPhase::LongBreak);
        assert_eq!(long_break.remaining_secs, 7);
        assert_eq!(long_break.completed_sessions, 2);

        clock.advance_monotonic_millis(7_000);
        assert_eq!(focus_of(&mut widget).phase, FocusPhase::Idle);
    }

    #[test]
    fn focus_partial_progress_stop_and_restart_rules() {
        let clock = ManualClock::new(0, 0);
        let mut widget = FocusWidget::with_schedule(clock.clone(), fast_schedule());

        widget
            .handle_action(WidgetAction::FocusStartWorkSecs(10))
            .expect("start");
        clock.advance_monotonic_millis(12_000);
        let into_break = focus_of(&mut widget);
        assert_eq!(into_break.phase, FocusPhase::ShortBreak);
        assert_eq!(into_break.remaining_secs, 3);
        assert_eq!(into_break.completed_sessions, 1);

        widget
            .handle_action(WidgetAction::FocusStartWorkSecs(10))
            .expect("restart abandons the break");
        let restarted = focus_of(&mut widget);
        assert_eq!(restarted.phase, FocusPhase::Work);
        assert_eq!(restarted.remaining_secs, 10);
        assert_eq!(restarted.completed_sessions, 1);

        clock.advance_monotonic_millis(4_000);
        widget
            .handle_action(WidgetAction::FocusStop)
            .expect("stop unfinished work");
        let stopped = focus_of(&mut widget);
        assert_eq!(stopped.phase, FocusPhase::Idle);
        assert_eq!(stopped.completed_sessions, 1);
        assert!(!stopped.dnd_active);

        widget.handle_action(WidgetAction::ToggleDnd).expect("dnd");
        widget
            .handle_action(WidgetAction::FocusStartWorkSecs(10))
            .expect("work again");
        clock.advance_monotonic_millis(10_000);
        widget
            .handle_action(WidgetAction::FocusStop)
            .expect("stop during the auto-started break");
        let after_break_stop = focus_of(&mut widget);
        assert_eq!(after_break_stop.phase, FocusPhase::Idle);
        assert_eq!(after_break_stop.completed_sessions, 2);
        assert!(after_break_stop.dnd_active);
        widget
            .handle_action(WidgetAction::ToggleDnd)
            .expect("dnd off");
        assert!(!focus_of(&mut widget).dnd_active);
    }

    #[test]
    fn focus_jump_zero_duration_and_disabled_long_break() {
        let clock = ManualClock::new(0, 0);
        let mut widget = FocusWidget::with_schedule(clock.clone(), fast_schedule());
        widget
            .handle_action(WidgetAction::FocusStartWorkSecs(10))
            .expect("start");
        clock.advance_monotonic_millis(15_000);
        let jumped = focus_of(&mut widget);
        assert_eq!(jumped.phase, FocusPhase::Idle);
        assert_eq!(jumped.completed_sessions, 1);
        clock.advance_monotonic_millis(60_000);
        assert_eq!(focus_of(&mut widget).completed_sessions, 1);

        let err = widget
            .handle_action(WidgetAction::FocusStartWorkSecs(0))
            .expect_err("zero work");
        assert!(err.to_string().contains("greater than zero"));
        assert_eq!(focus_of(&mut widget).phase, FocusPhase::Idle);
        assert_eq!(focus_of(&mut widget).completed_sessions, 1);

        let foreign = widget
            .handle_action(WidgetAction::CountdownReset)
            .expect_err("foreign action");
        assert!(foreign.to_string().contains("focus"));

        let mut instant = FocusWidget::with_schedule(
            clock.clone(),
            FocusSchedule {
                short_break_secs: 0,
                long_break_secs: 0,
                sessions_before_long_break: 4,
            },
        );
        instant
            .handle_action(WidgetAction::FocusStartWorkSecs(5))
            .expect("start");
        clock.advance_monotonic_millis(5_000);
        let skipped_break = focus_of(&mut instant);
        assert_eq!(skipped_break.phase, FocusPhase::Idle);
        assert_eq!(skipped_break.completed_sessions, 1);

        let shared = ManualClock::new(0, 0);
        let mut shorts_only = FocusWidget::with_schedule(
            shared.clone(),
            FocusSchedule {
                short_break_secs: 1,
                long_break_secs: 30,
                sessions_before_long_break: 0,
            },
        );
        for expected in 1..4 {
            shorts_only
                .handle_action(WidgetAction::FocusStartWorkSecs(1))
                .expect("work");
            shared.advance_millis(1_000);
            let on_break = focus_of(&mut shorts_only);
            assert_eq!(on_break.phase, FocusPhase::ShortBreak);
            assert_eq!(on_break.completed_sessions, expected);
            shared.advance_millis(1_000);
            assert_eq!(focus_of(&mut shorts_only).phase, FocusPhase::Idle);
        }
    }

    #[test]
    fn registry_shares_one_clock_across_time_widgets() {
        let clock = ManualClock::new(CONTRACT_EPOCH_MILLIS, TURKEY_OFFSET_SECS);
        let mut registry = crate::WidgetRegistry::new();
        register_time_widgets(&mut registry, clock.clone());

        let mut ids = registry.registered_ids();
        ids.sort_by_key(|id| format!("{id:?}"));
        assert_eq!(
            ids,
            vec![
                WidgetId::Clock,
                WidgetId::Countdown,
                WidgetId::DayProgress,
                WidgetId::Focus,
                WidgetId::Stopwatch,
            ]
        );

        let snapshot = registry.poll(WidgetId::Clock).expect("clock");
        assert_eq!(
            snapshot,
            WidgetSnapshot::Clock(ClockSnapshot {
                formatted_time: "22:15".to_owned(),
                formatted_date: "16 Ara 2026".to_owned(),
                weekday: "Çarşamba".to_owned(),
                epoch_secs: 1_797_448_500,
            })
        );

        registry
            .dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchStartPause)
            .expect("start stopwatch");
        registry
            .dispatch(WidgetId::Countdown, WidgetAction::CountdownStartSecs(30))
            .expect("start countdown");
        registry
            .dispatch(WidgetId::Focus, WidgetAction::FocusStartWorkSecs(60))
            .expect("start focus");
        clock.advance_millis(60_000);

        match registry.poll(WidgetId::Clock).expect("clock after advance") {
            WidgetSnapshot::Clock(snapshot) => assert_eq!(snapshot.formatted_time, "22:16"),
            other => panic!("expected clock, got {other:?}"),
        }
        match registry.poll(WidgetId::Stopwatch).expect("stopwatch") {
            WidgetSnapshot::Stopwatch(snapshot) => {
                assert!(snapshot.running);
                assert_eq!(snapshot.elapsed_ms, 60_000);
            }
            other => panic!("expected stopwatch, got {other:?}"),
        }
        match registry.poll(WidgetId::Countdown).expect("countdown") {
            WidgetSnapshot::Countdown(snapshot) => assert_eq!(snapshot.remaining_secs, 0),
            other => panic!("expected countdown, got {other:?}"),
        }
        match registry.poll(WidgetId::Focus).expect("focus") {
            WidgetSnapshot::Focus(snapshot) => {
                assert_eq!(snapshot.phase, FocusPhase::ShortBreak);
                assert_eq!(snapshot.completed_sessions, 1);
                assert_eq!(
                    snapshot.remaining_secs,
                    FocusSchedule::default().short_break_secs
                );
            }
            other => panic!("expected focus, got {other:?}"),
        }

        let err = registry
            .dispatch(WidgetId::DayProgress, WidgetAction::RefreshWeather)
            .expect_err("day progress action");
        assert!(err.to_string().contains("day progress"));
    }

    #[test]
    fn system_clock_reports_a_plausible_instant() {
        let clock = SystemClock;
        let wall = clock.wall_time();
        assert!(wall.unix_millis > 1_577_836_800_000);
        assert!(wall.unix_millis < 4_102_444_800_000);
        assert!((-86_400..86_400).contains(&wall.utc_offset_secs));
        let earlier = clock.monotonic_millis();
        let later = clock.monotonic_millis();
        assert!(later >= earlier);

        let mut widget = ClockWidget::new(clock);
        let snapshot = clock_of(&mut widget);
        assert_eq!(snapshot.formatted_time.len(), 5);
        assert!(snapshot.formatted_date.contains(' '));
        assert_ne!(snapshot.weekday, "");
    }

    #[test]
    fn default_focus_schedule_matches_classic_pomodoro() {
        let schedule = FocusSchedule::default();
        assert_eq!(schedule.short_break_secs, 5 * 60);
        assert_eq!(schedule.long_break_secs, 15 * 60);
        assert_eq!(schedule.sessions_before_long_break, 4);
    }
}
