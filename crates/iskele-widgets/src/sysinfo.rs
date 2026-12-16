//! System stats, network throughput, and local storage backends.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). These providers read Linux
//! `/proc` and `/sys`. They never open a network socket or start an AI client.
//!
//! # System stats
//!
//! [`SystemStatsWidget`] reports:
//!
//! - CPU percent from the aggregate `cpu` line of `/proc/stat`. Idle time is
//!   `idle + iowait`. Guest jiffies are already included in `user` and `nice`,
//!   so they are not added again. The first poll is `0` because a percent
//!   needs two samples. A counter reset yields `0` for that interval.
//! - RAM from `/proc/meminfo`. `MemAvailable` is the used-memory baseline.
//!   Without it, used memory is `MemTotal - MemFree - Buffers - Cached -
//!   SReclaimable`. Values are kibibytes in the file and bytes in the snapshot.
//! - CPU temperature from a CPU hwmon chip (`coretemp`, `k10temp`, `zenpower`,
//!   `k8temp`, `cpu_thermal`), preferring `Tdie`, then `Tctl`, then `Package`.
//!   With only per-core inputs, the hottest core is used. Otherwise the first
//!   CPU thermal zone (`x86_pkg_temp`, then any type whose name contains
//!   `cpu`) supplies the reading. Inputs are millidegrees Celsius.
//! - Optional GPU percent and temperature. DRM `gpu_busy_percent` and the
//!   card hwmon `edge` temperature win. A GPU hwmon chip fills a missing
//!   temperature. `nvidia-smi` fills whatever sysfs still left empty, and a
//!   query that exceeds 1.5s is abandoned.
//!
//! # Network and storage
//!
//! [`NetSpeedWidget`] turns `/proc/net/dev` byte counters into bytes per second.
//! Loopback is ignored. An interface that is up and has the lowest-metric
//! default route in `/proc/net/route` is the active one; otherwise an up
//! interface, otherwise the default route even if it is down. The first poll
//! and a zero-length interval report `0`. Rates round to the nearest byte.
//!
//! [`StorageWidget`] keeps real local mounts from `/proc/mounts` and asks
//! `statvfs` for used and total bytes (`f_blocks - f_bfree`, times
//! `f_frsize`). Virtual and remote types such as `tmpfs`, `proc`, `sysfs`,
//! and `squashfs` are dropped. Octal escapes (`\040`, and UTF-8 bytes such as
//! `\303\251`) are decoded. The label is `Root` for `/` and the last path
//! component otherwise.
//!
//! [`TelemetrySource`] supplies every read, directory listing, `statvfs`
//! result, monotonic millisecond, and `nvidia-smi` text. Tests use fixtures,
//! so the expected numbers do not depend on the runner's hardware.

use iskele_core::widget::SystemStatsSnapshot;
use iskele_core::{
    IskeleError, NetSpeedSnapshot, Result, StorageMount, StorageSnapshot, WidgetAction, WidgetId,
    WidgetProvider, WidgetSnapshot,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

const PROC_STAT: &str = "/proc/stat";
const PROC_MEMINFO: &str = "/proc/meminfo";
const PROC_NET_DEV: &str = "/proc/net/dev";
const PROC_NET_ROUTE: &str = "/proc/net/route";
const PROC_MOUNTS: &str = "/proc/mounts";
const SYS_HWMON: &str = "/sys/class/hwmon";
const SYS_THERMAL: &str = "/sys/class/thermal";
const SYS_DRM: &str = "/sys/class/drm";
const SYS_NET: &str = "/sys/class/net";

const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_millis(1_500);
const NVIDIA_SMI_POLL: Duration = Duration::from_millis(25);

/// Rank at which a hwmon label is only a core, or has no label at all.
const PLAIN_CPU_LABEL_RANK: u8 = 3;

/// Kernel pseudo-filesystems and network shares.
///
/// `tmpfs`, `proc`, `sysfs`, and `squashfs` are the types called out for this
/// widget. The remaining names are other virtual filesystems and remote
/// exports, so snap images, `/run`, and NFS mounts are not shown as disks.
/// The slice is sorted for binary search.
const VIRTUAL_FILESYSTEMS: &[&str] = &[
    "9p",
    "afs",
    "autofs",
    "binfmt_misc",
    "bpf",
    "ceph",
    "cgroup",
    "cgroup2",
    "cifs",
    "configfs",
    "debugfs",
    "devpts",
    "devtmpfs",
    "efivarfs",
    "fuse.gvfsd-fuse",
    "fuse.portal",
    "fuse.rclone",
    "fuse.sshfs",
    "fusectl",
    "glusterfs",
    "hugetlbfs",
    "mqueue",
    "nfs",
    "nfs4",
    "nsfs",
    "overlay",
    "proc",
    "pstore",
    "ramfs",
    "rootfs",
    "rpc_pipefs",
    "securityfs",
    "selinuxfs",
    "smb3",
    "smbfs",
    "squashfs",
    "sysfs",
    "tmpfs",
    "tracefs",
];

/// Block counts for one mount, as reported by `statvfs` or a fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilesystemUsage {
    /// `f_blocks * f_frsize`.
    pub total_bytes: u64,
    /// `(f_blocks - f_bfree) * f_frsize`, matching the used column of `df`.
    pub used_bytes: u64,
}

/// Reads the files, mount usage, clock, and optional `nvidia-smi` text a
/// telemetry widget needs.
///
/// Production uses [`LinuxTelemetry`]. Tests supply fixture contents so CI
/// does not depend on the runner's CPU, disks, or network hardware.
pub trait TelemetrySource: Send + Sync {
    /// Entire file contents. Missing paths return an error.
    fn read_text(&self, path: &str) -> io::Result<String>;

    /// Immediate child names of a directory, in any order.
    fn list_dir(&self, path: &str) -> io::Result<Vec<String>>;

    /// Used and total bytes for a mount point.
    fn filesystem_usage(&self, mount_point: &str) -> io::Result<FilesystemUsage>;

    /// Monotonic milliseconds from an arbitrary origin.
    fn monotonic_millis(&self) -> u64;

    /// `nvidia-smi` CSV (`utilization.gpu`, `temperature.gpu`) when a GPU
    /// query is available.
    fn nvidia_smi_query(&self) -> Option<String>;
}

/// Production source: `/proc`, `/sys`, `statvfs`, and `nvidia-smi`.
#[derive(Debug, Default, Clone, Copy)]
pub struct LinuxTelemetry;

impl TelemetrySource for LinuxTelemetry {
    fn read_text(&self, path: &str) -> io::Result<String> {
        fs::read_to_string(path)
    }

    fn list_dir(&self, path: &str) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_owned());
            }
        }
        names.sort_unstable();
        Ok(names)
    }

    fn filesystem_usage(&self, mount_point: &str) -> io::Result<FilesystemUsage> {
        statvfs_usage(mount_point)
    }

    fn monotonic_millis(&self) -> u64 {
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        let origin = ORIGIN.get_or_init(Instant::now);
        u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn nvidia_smi_query(&self) -> Option<String> {
        query_nvidia_smi()
    }
}

/// CPU, RAM, temperature, and optional GPU utilization.
#[derive(Debug)]
pub struct SystemStatsWidget<S> {
    source: S,
    previous_cpu: Option<CpuTimes>,
}

/// Active-interface throughput computed across `/proc/net/dev` samples.
#[derive(Debug)]
pub struct NetSpeedWidget<S> {
    source: S,
    baseline: Option<NetBaseline>,
}

/// Local mount usage from `/proc/mounts` and `statvfs`.
#[derive(Debug)]
pub struct StorageWidget<S> {
    source: S,
}

impl<S: TelemetrySource> SystemStatsWidget<S> {
    /// Samples `source` on each poll. The first CPU percent is `0`.
    #[must_use]
    pub fn new(source: S) -> Self {
        Self {
            source,
            previous_cpu: None,
        }
    }
}

impl<S: TelemetrySource> NetSpeedWidget<S> {
    /// Samples `source` on each poll. The first rates are `0`.
    #[must_use]
    pub fn new(source: S) -> Self {
        Self {
            source,
            baseline: None,
        }
    }
}

impl<S: TelemetrySource> StorageWidget<S> {
    /// Samples `source` on each poll.
    #[must_use]
    pub fn new(source: S) -> Self {
        Self { source }
    }
}

impl<S: TelemetrySource> WidgetProvider for SystemStatsWidget<S> {
    fn id(&self) -> WidgetId {
        WidgetId::SystemStats
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let stat = read_required(&self.source, PROC_STAT)?;
        let current = parse_cpu_times(&stat)?;
        let meminfo = read_required(&self.source, PROC_MEMINFO)?;
        let (memory_used_bytes, memory_total_bytes) = parse_meminfo(&meminfo)?;
        let cpu_percent = self
            .previous_cpu
            .map_or(0.0, |previous| cpu_percent(previous, current));
        let cpu_temp_c = read_cpu_temp(&self.source);
        let gpu = read_gpu(&self.source);
        self.previous_cpu = Some(current);
        Ok(WidgetSnapshot::SystemStats(SystemStatsSnapshot {
            cpu_percent,
            memory_used_bytes,
            memory_total_bytes,
            cpu_temp_c,
            gpu_percent: gpu.percent,
            gpu_temp_c: gpu.temp_c,
        }))
    }

    fn handle_action(&mut self, _action: WidgetAction) -> Result<()> {
        unsupported_action("system stats")
    }
}

impl<S: TelemetrySource> WidgetProvider for NetSpeedWidget<S> {
    fn id(&self) -> WidgetId {
        WidgetId::NetSpeed
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let text = read_required(&self.source, PROC_NET_DEV)?;
        let ifaces = parse_net_dev(&text);
        let routes = read_optional(&self.source, PROC_NET_ROUTE)
            .map(|text| parse_default_routes(&text))
            .unwrap_or_default();
        let operstate = read_operstates(&self.source, &ifaces);
        let selected = choose_interface(&ifaces, &routes, &operstate);
        let now = self.source.monotonic_millis();
        let (rx_bytes_per_sec, tx_bytes_per_sec) = selected.as_deref().map_or((0, 0), |name| {
            net_rates(self.baseline.as_ref(), name, &ifaces, now)
        });
        if self
            .baseline
            .as_ref()
            .is_none_or(|baseline| now > baseline.at_millis)
        {
            self.baseline = Some(NetBaseline::from_ifaces(now, &ifaces));
        }
        let connected = selected
            .as_deref()
            .is_some_and(|name| is_connected(name, &operstate, &routes));
        Ok(WidgetSnapshot::NetSpeed(NetSpeedSnapshot {
            interface: selected.unwrap_or_default(),
            rx_bytes_per_sec,
            tx_bytes_per_sec,
            connected,
        }))
    }

    fn handle_action(&mut self, _action: WidgetAction) -> Result<()> {
        unsupported_action("net speed")
    }
}

impl<S: TelemetrySource> WidgetProvider for StorageWidget<S> {
    fn id(&self) -> WidgetId {
        WidgetId::Storage
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        let text = read_required(&self.source, PROC_MOUNTS)?;
        let mut mounts = Vec::new();
        for mount in real_local_mounts(&parse_mounts(&text)) {
            let Ok(usage) = self.source.filesystem_usage(&mount.mount_point) else {
                continue;
            };
            if usage.total_bytes == 0 || usage.used_bytes > usage.total_bytes {
                continue;
            }
            mounts.push(StorageMount {
                label: mount_label(&mount.mount_point),
                mount_point: mount.mount_point,
                used_bytes: usage.used_bytes,
                total_bytes: usage.total_bytes,
            });
        }
        Ok(WidgetSnapshot::Storage(StorageSnapshot { mounts }))
    }

    fn handle_action(&mut self, _action: WidgetAction) -> Result<()> {
        unsupported_action("storage")
    }
}

/// Register the three telemetry providers on the live Linux source.
pub fn register_telemetry_widgets(registry: &mut crate::WidgetRegistry) {
    register_telemetry_widgets_with(registry, LinuxTelemetry);
}

/// Register the three telemetry providers on one shared source.
pub fn register_telemetry_widgets_with<S>(registry: &mut crate::WidgetRegistry, source: S)
where
    S: TelemetrySource + Clone + 'static,
{
    registry.register(Box::new(SystemStatsWidget::new(source.clone())));
    registry.register(Box::new(NetSpeedWidget::new(source.clone())));
    registry.register(Box::new(StorageWidget::new(source)));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CpuTimes {
    idle: u64,
    total: u64,
}

#[derive(Debug, Clone, Copy)]
struct BytePair {
    rx: u64,
    tx: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IfaceCounters {
    name: String,
    rx_bytes: u64,
    tx_bytes: u64,
}

#[derive(Debug, Clone)]
struct NetBaseline {
    at_millis: u64,
    by_name: HashMap<String, BytePair>,
}

impl NetBaseline {
    fn from_ifaces(at_millis: u64, ifaces: &[IfaceCounters]) -> Self {
        let by_name = ifaces
            .iter()
            .map(|iface| {
                (
                    iface.name.clone(),
                    BytePair {
                        rx: iface.rx_bytes,
                        tx: iface.tx_bytes,
                    },
                )
            })
            .collect();
        Self { at_millis, by_name }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedMount {
    mount_point: String,
    fs_type: String,
}

#[derive(Debug, Clone)]
struct DefaultRoute {
    interface: String,
    metric: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct GpuSample {
    percent: Option<f32>,
    temp_c: Option<f32>,
}

struct TempReading {
    index: u32,
    label: String,
    celsius: f32,
}

fn unsupported_action(widget: &str) -> Result<()> {
    Err(IskeleError::Widget(format!(
        "{widget} does not handle actions"
    )))
}

fn parse_failure(path: &str) -> IskeleError {
    IskeleError::Widget(format!("failed to parse {path}"))
}

fn read_required(source: &impl TelemetrySource, path: &str) -> Result<String> {
    source.read_text(path).map_err(|error| IskeleError::Io {
        path: Some(PathBuf::from(path)),
        source: error,
    })
}

fn read_optional(source: &impl TelemetrySource, path: &str) -> Option<String> {
    source.read_text(path).ok()
}

fn parse_cpu_times(stat: &str) -> Result<CpuTimes> {
    for line in stat.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("cpu") {
            continue;
        }
        let mut fields = [0_u64; 8];
        let mut count = 0_usize;
        for (slot, token) in fields.iter_mut().zip(parts) {
            *slot = token.parse::<u64>().map_err(|_| parse_failure(PROC_STAT))?;
            count += 1;
        }
        if count < 4 {
            return Err(parse_failure(PROC_STAT));
        }
        // idle + iowait. `steal` is fields[7]. Guest counters are not added.
        let idle = fields[3].saturating_add(fields[4]);
        let total = fields.iter().copied().fold(0, u64::saturating_add);
        return Ok(CpuTimes { idle, total });
    }
    Err(parse_failure(PROC_STAT))
}

fn cpu_percent(previous: CpuTimes, current: CpuTimes) -> f32 {
    if current.total < previous.total || current.idle < previous.idle {
        return 0.0;
    }
    let total = current.total - previous.total;
    if total == 0 {
        return 0.0;
    }
    let idle = (current.idle - previous.idle).min(total);
    let busy = total - idle;
    let percent = f64::from(u32::try_from(busy).unwrap_or(u32::MAX)) * 100.0
        / f64::from(u32::try_from(total).unwrap_or(u32::MAX));
    #[allow(clippy::cast_possible_truncation)]
    {
        percent.clamp(0.0, 100.0) as f32
    }
}

fn parse_meminfo(text: &str) -> Result<(u64, u64)> {
    let mut total_kb = None;
    let mut available_kb = None;
    let mut free_kb = None;
    let mut buffers_kb = 0_u64;
    let mut cached_kb = 0_u64;
    let mut reclaimable_kb = 0_u64;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(raw) = parts.next() else {
            continue;
        };
        let Ok(value) = raw.parse::<u64>() else {
            continue;
        };
        match key {
            "MemTotal:" => total_kb = Some(value),
            "MemAvailable:" => available_kb = Some(value),
            "MemFree:" => free_kb = Some(value),
            "Buffers:" => buffers_kb = value,
            "Cached:" => cached_kb = value,
            "SReclaimable:" => reclaimable_kb = value,
            _ => {}
        }
    }
    let Some(total_kb) = total_kb else {
        return Err(parse_failure(PROC_MEMINFO));
    };
    let used_kb = if let Some(available_kb) = available_kb {
        total_kb.saturating_sub(available_kb)
    } else {
        let Some(free_kb) = free_kb else {
            return Err(parse_failure(PROC_MEMINFO));
        };
        total_kb
            .saturating_sub(free_kb)
            .saturating_sub(buffers_kb)
            .saturating_sub(cached_kb)
            .saturating_sub(reclaimable_kb)
    };
    Ok((used_kb.saturating_mul(1024), total_kb.saturating_mul(1024)))
}

fn parse_millicelsius(text: &str) -> Option<f32> {
    let raw: f64 = text.trim().parse().ok()?;
    if !raw.is_finite() {
        return None;
    }
    let celsius = raw / 1000.0;
    if (-40.0..=150.0).contains(&celsius) {
        #[allow(clippy::cast_possible_truncation)]
        {
            Some(celsius as f32)
        }
    } else {
        None
    }
}

fn parse_loose_f32(text: &str) -> Option<f32> {
    let trimmed = text.trim();
    let trimmed = trimmed.trim_start_matches('[').trim_end_matches(']');
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("n/a")
        || trimmed.eq_ignore_ascii_case("na")
    {
        return None;
    }
    trimmed.parse().ok()
}

fn parse_percent(text: &str) -> Option<f32> {
    let value = parse_loose_f32(text)?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(value.min(100.0))
}

fn parse_celsius(text: &str) -> Option<f32> {
    let value = parse_loose_f32(text)?;
    if (-40.0..=150.0).contains(&value) {
        Some(value)
    } else {
        None
    }
}

fn parse_nvidia_smi(text: &str) -> (Option<f32>, Option<f32>) {
    let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return (None, None);
    };
    let mut parts = line.split(',');
    let percent = parts.next().and_then(parse_percent);
    let temp_c = parts.next().and_then(parse_celsius);
    (percent, temp_c)
}

fn temp_input_index(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("temp")?.strip_suffix("_input")?;
    if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

fn read_temp_inputs(source: &impl TelemetrySource, dir: &str) -> Vec<TempReading> {
    let Ok(entries) = source.list_dir(dir) else {
        return Vec::new();
    };
    let mut readings = Vec::new();
    for name in entries {
        let Some(index) = temp_input_index(&name) else {
            continue;
        };
        let Some(celsius) = read_optional(source, &format!("{dir}/{name}"))
            .and_then(|text| parse_millicelsius(&text))
        else {
            continue;
        };
        let label = read_optional(source, &format!("{dir}/temp{index}_label")).unwrap_or_default();
        readings.push(TempReading {
            index,
            label: label.trim().to_owned(),
            celsius,
        });
    }
    readings
}

fn is_cpu_hwmon(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "coretemp" | "k10temp" | "zenpower" | "k8temp" | "cpu_thermal" | "cpu-thermal"
    )
}

fn cpu_label_rank(label: &str) -> u8 {
    let label = label.to_ascii_lowercase();
    if label.contains("tdie") {
        0
    } else if label.contains("tctl") {
        1
    } else if label.contains("package") {
        2
    } else {
        PLAIN_CPU_LABEL_RANK
    }
}

fn pick_cpu_temp(readings: &[TempReading]) -> Option<f32> {
    let best_rank = readings
        .iter()
        .map(|reading| cpu_label_rank(&reading.label))
        .min()?;
    if best_rank < PLAIN_CPU_LABEL_RANK {
        return readings
            .iter()
            .filter(|reading| cpu_label_rank(&reading.label) == best_rank)
            .min_by_key(|reading| reading.index)
            .map(|reading| reading.celsius);
    }
    readings
        .iter()
        .map(|reading| reading.celsius)
        .max_by(f32::total_cmp)
}

fn cpu_temp_from_hwmon(source: &impl TelemetrySource) -> Option<f32> {
    let mut chips = source.list_dir(SYS_HWMON).ok()?;
    chips.sort_unstable();
    for chip in chips {
        let dir = format!("{SYS_HWMON}/{chip}");
        let Some(name) = read_optional(source, &format!("{dir}/name")) else {
            continue;
        };
        if !is_cpu_hwmon(&name) {
            continue;
        }
        if let Some(temp) = pick_cpu_temp(&read_temp_inputs(source, &dir)) {
            return Some(temp);
        }
    }
    None
}

fn thermal_type_rank(kind: &str) -> Option<u8> {
    let kind = kind.trim().to_ascii_lowercase();
    if kind == "x86_pkg_temp" {
        Some(0)
    } else if kind.contains("pkg") || kind.contains("package") {
        Some(1)
    } else if kind.contains("cpu") {
        Some(2)
    } else {
        None
    }
}

fn cpu_temp_from_thermal(source: &impl TelemetrySource) -> Option<f32> {
    let mut zones = source.list_dir(SYS_THERMAL).ok()?;
    zones.sort_unstable();
    let mut best: Option<(u8, String, f32)> = None;
    for zone in zones {
        if !zone.starts_with("thermal_zone") {
            continue;
        }
        let dir = format!("{SYS_THERMAL}/{zone}");
        let Some(kind) = read_optional(source, &format!("{dir}/type")) else {
            continue;
        };
        let Some(rank) = thermal_type_rank(&kind) else {
            continue;
        };
        let Some(temp) = read_optional(source, &format!("{dir}/temp"))
            .and_then(|text| parse_millicelsius(&text))
        else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some((best_rank, best_zone, _)) => {
                rank < *best_rank || (rank == *best_rank && zone < *best_zone)
            }
        };
        if replace {
            best = Some((rank, zone, temp));
        }
    }
    best.map(|(_, _, temp)| temp)
}

fn read_cpu_temp(source: &impl TelemetrySource) -> Option<f32> {
    cpu_temp_from_hwmon(source).or_else(|| cpu_temp_from_thermal(source))
}

fn is_drm_card(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("card") else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_gpu_hwmon(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "amdgpu" | "nouveau" | "nvidia" | "radeon" | "i915" | "xe"
    )
}

fn gpu_label_rank(label: &str) -> u8 {
    let label = label.to_ascii_lowercase();
    if label.contains("edge") {
        0
    } else if label.is_empty() {
        1
    } else if label.contains("junction") || label.contains("hotspot") {
        2
    } else {
        3
    }
}

fn pick_gpu_temp(readings: &[TempReading]) -> Option<f32> {
    readings
        .iter()
        .min_by_key(|reading| (gpu_label_rank(&reading.label), reading.index))
        .map(|reading| reading.celsius)
}

fn drm_cards(source: &impl TelemetrySource) -> Vec<String> {
    let mut cards = source.list_dir(SYS_DRM).unwrap_or_default();
    cards.retain(|name| is_drm_card(name));
    cards.sort_unstable();
    cards
}

fn gpu_temp_in_hwmon_root(source: &impl TelemetrySource, root: &str) -> Option<f32> {
    let mut chips = source.list_dir(root).ok()?;
    chips.sort_unstable();
    for chip in chips {
        if let Some(temp) = pick_gpu_temp(&read_temp_inputs(source, &format!("{root}/{chip}"))) {
            return Some(temp);
        }
    }
    None
}

fn sample_drm_card(source: &impl TelemetrySource, card: &str) -> GpuSample {
    let device = format!("{SYS_DRM}/{card}/device");
    GpuSample {
        percent: read_optional(source, &format!("{device}/gpu_busy_percent"))
            .and_then(|text| parse_percent(&text)),
        temp_c: gpu_temp_in_hwmon_root(source, &format!("{device}/hwmon")),
    }
}

fn gpu_temp_from_hwmon(source: &impl TelemetrySource) -> Option<f32> {
    let mut chips = source.list_dir(SYS_HWMON).ok()?;
    chips.sort_unstable();
    for chip in chips {
        let dir = format!("{SYS_HWMON}/{chip}");
        let Some(name) = read_optional(source, &format!("{dir}/name")) else {
            continue;
        };
        if !is_gpu_hwmon(&name) {
            continue;
        }
        if let Some(temp) = pick_gpu_temp(&read_temp_inputs(source, &dir)) {
            return Some(temp);
        }
    }
    None
}

fn gpu_score(sample: GpuSample) -> i32 {
    i32::from(sample.percent.is_some()) + i32::from(sample.temp_c.is_some())
}

fn read_gpu(source: &impl TelemetrySource) -> GpuSample {
    let mut best = GpuSample::default();
    let mut best_score = 0_i32;
    for card in drm_cards(source) {
        let sample = sample_drm_card(source, &card);
        let score = gpu_score(sample);
        if score > best_score {
            best = sample;
            best_score = score;
        }
        if best_score == 2 {
            break;
        }
    }
    if best.temp_c.is_none() {
        best.temp_c = gpu_temp_from_hwmon(source);
    }
    if best.percent.is_none() || best.temp_c.is_none() {
        if let Some(text) = source.nvidia_smi_query() {
            let (percent, temp_c) = parse_nvidia_smi(&text);
            if best.percent.is_none() {
                best.percent = percent;
            }
            if best.temp_c.is_none() {
                best.temp_c = temp_c;
            }
        }
    }
    best
}

fn parse_net_dev(text: &str) -> Vec<IfaceCounters> {
    let mut ifaces = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next().and_then(|token| token.strip_suffix(':')) else {
            continue;
        };
        let numbers: Vec<u64> = parts.filter_map(|token| token.parse().ok()).collect();
        if numbers.len() < 9 {
            continue;
        }
        ifaces.push(IfaceCounters {
            name: name.to_owned(),
            rx_bytes: numbers[0],
            tx_bytes: numbers[8],
        });
    }
    ifaces
}

fn parse_default_routes(text: &str) -> Vec<DefaultRoute> {
    let mut routes = Vec::new();
    for line in text.lines() {
        let columns: Vec<&str> = line.split_whitespace().collect();
        if columns.len() < 7 || columns[1] != "00000000" {
            continue;
        }
        let Ok(metric) = columns[6].parse::<u32>() else {
            continue;
        };
        routes.push(DefaultRoute {
            interface: columns[0].to_owned(),
            metric,
        });
    }
    routes
}

fn read_operstates(
    source: &impl TelemetrySource,
    ifaces: &[IfaceCounters],
) -> HashMap<String, String> {
    let mut states = HashMap::new();
    for iface in ifaces {
        if iface.name == "lo" {
            continue;
        }
        let path = format!("{SYS_NET}/{}/operstate", iface.name);
        if let Some(state) = read_optional(source, &path) {
            states.insert(iface.name.clone(), state);
        }
    }
    states
}

fn metric_of(routes: &[DefaultRoute], name: &str) -> Option<u32> {
    routes
        .iter()
        .filter(|route| route.interface == name)
        .map(|route| route.metric)
        .min()
}

fn is_oper_up(operstate: &HashMap<String, String>, name: &str) -> bool {
    operstate
        .get(name)
        .is_some_and(|state| state.trim() == "up")
}

fn choose_interface(
    ifaces: &[IfaceCounters],
    routes: &[DefaultRoute],
    operstate: &HashMap<String, String>,
) -> Option<String> {
    let mut real: Vec<&IfaceCounters> = ifaces.iter().filter(|iface| iface.name != "lo").collect();
    if real.is_empty() {
        return None;
    }
    if let Some(name) = lowest_metric(
        real.iter()
            .copied()
            .filter(|iface| is_oper_up(operstate, &iface.name)),
        routes,
    ) {
        return Some(name);
    }
    let mut up: Vec<&IfaceCounters> = real
        .iter()
        .copied()
        .filter(|iface| is_oper_up(operstate, &iface.name))
        .collect();
    if let Some(iface) = busiest(&mut up) {
        return Some(iface.name.clone());
    }
    if let Some(name) = lowest_metric(real.iter().copied(), routes) {
        return Some(name);
    }
    busiest(&mut real).map(|iface| iface.name.clone())
}

fn lowest_metric<'a>(
    ifaces: impl Iterator<Item = &'a IfaceCounters>,
    routes: &[DefaultRoute],
) -> Option<String> {
    let mut matched: Vec<&IfaceCounters> = ifaces
        .filter(|iface| metric_of(routes, &iface.name).is_some())
        .collect();
    matched.sort_by(|left, right| {
        metric_of(routes, &left.name)
            .cmp(&metric_of(routes, &right.name))
            .then_with(|| left.name.cmp(&right.name))
    });
    matched.first().map(|iface| iface.name.clone())
}

fn busiest<'a>(ifaces: &'a mut [&'a IfaceCounters]) -> Option<&'a IfaceCounters> {
    ifaces.sort_by(|left, right| {
        let left_bytes = left.rx_bytes.saturating_add(left.tx_bytes);
        let right_bytes = right.rx_bytes.saturating_add(right.tx_bytes);
        right_bytes
            .cmp(&left_bytes)
            .then_with(|| left.name.cmp(&right.name))
    });
    ifaces.first().copied()
}

fn is_connected(name: &str, operstate: &HashMap<String, String>, routes: &[DefaultRoute]) -> bool {
    let has_route = routes.iter().any(|route| route.interface == name);
    match operstate.get(name).map(|state| state.trim()) {
        Some("up" | "unknown") => true,
        Some(_) => false,
        None => has_route,
    }
}

fn net_rates(
    baseline: Option<&NetBaseline>,
    name: &str,
    ifaces: &[IfaceCounters],
    now: u64,
) -> (u64, u64) {
    let Some(baseline) = baseline else {
        return (0, 0);
    };
    if now <= baseline.at_millis {
        return (0, 0);
    }
    let Some(previous) = baseline.by_name.get(name) else {
        return (0, 0);
    };
    let Some(current) = ifaces.iter().find(|iface| iface.name == name) else {
        return (0, 0);
    };
    let elapsed = now - baseline.at_millis;
    (
        bytes_per_sec(previous.rx, current.rx_bytes, elapsed),
        bytes_per_sec(previous.tx, current.tx_bytes, elapsed),
    )
}

fn bytes_per_sec(previous: u64, current: u64, elapsed_millis: u64) -> u64 {
    if elapsed_millis == 0 || current < previous {
        return 0;
    }
    let delta = current - previous;
    delta
        .saturating_mul(1_000)
        .saturating_add(elapsed_millis / 2)
        / elapsed_millis
}

fn unescape_mount_token(raw: &str) -> String {
    let raw_bytes = raw.as_bytes();
    let mut bytes = Vec::with_capacity(raw_bytes.len());
    let mut index = 0_usize;
    while index < raw_bytes.len() {
        if raw_bytes[index] == b'\\' && index + 3 < raw_bytes.len() {
            let octal = &raw[index + 1..index + 4];
            if octal.bytes().all(|byte| (b'0'..=b'7').contains(&byte)) {
                if let Ok(value) = u8::from_str_radix(octal, 8) {
                    bytes.push(value);
                    index += 4;
                    continue;
                }
            }
        }
        bytes.push(raw_bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse_mounts(text: &str) -> Vec<ParsedMount> {
    let mut mounts = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(_device) = fields.next() else {
            continue;
        };
        let Some(mount_point) = fields.next() else {
            continue;
        };
        let Some(fs_type) = fields.next() else {
            continue;
        };
        mounts.push(ParsedMount {
            mount_point: unescape_mount_token(mount_point),
            fs_type: unescape_mount_token(fs_type),
        });
    }
    mounts
}

fn is_virtual_or_remote(fs_type: &str) -> bool {
    VIRTUAL_FILESYSTEMS.binary_search(&fs_type).is_ok()
        || fs_type.starts_with("fuse.gvfs")
        || fs_type.starts_with("fuse.portal")
}

fn real_local_mounts(parsed: &[ParsedMount]) -> Vec<ParsedMount> {
    let mut seen = HashSet::new();
    let mut mounts = Vec::new();
    for mount in parsed {
        if mount.mount_point.is_empty() || is_virtual_or_remote(&mount.fs_type) {
            continue;
        }
        if seen.insert(mount.mount_point.clone()) {
            mounts.push(mount.clone());
        }
    }
    mounts
}

fn mount_label(mount_point: &str) -> String {
    if mount_point == "/" {
        return "Root".to_owned();
    }
    mount_point
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(mount_point)
        .to_owned()
}

fn query_nvidia_smi() -> Option<String> {
    let mut child = Command::new("nvidia-smi")
        .args([
            "--query-gpu=utilization.gpu,temperature.gpu",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= NVIDIA_SMI_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => thread::sleep(NVIDIA_SMI_POLL),
            Err(_) => return None,
        }
    };
    if !status.success() {
        return None;
    }
    let mut stdout = child.stdout.take()?;
    let mut text = String::new();
    stdout.read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(unix)]
fn statvfs_usage(mount_point: &str) -> io::Result<FilesystemUsage> {
    let path = std::ffi::CString::new(mount_point)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a NUL-terminated C string and stays alive for the call.
    // `stat` is writable storage for one `statvfs` result. `statvfs` does not
    // retain either pointer.
    let rc = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `statvfs` returned 0, so it initialized every field we read.
    let stat = unsafe { stat.assume_init() };
    let mut frsize = as_u64(stat.f_frsize);
    if frsize == 0 {
        frsize = as_u64(stat.f_bsize);
    }
    let blocks = as_u64(stat.f_blocks);
    let free = as_u64(stat.f_bfree);
    let total_bytes = blocks.saturating_mul(frsize);
    let free_bytes = free.saturating_mul(frsize);
    Ok(FilesystemUsage {
        total_bytes,
        used_bytes: total_bytes.saturating_sub(free_bytes),
    })
}

#[cfg(not(unix))]
fn statvfs_usage(_mount_point: &str) -> io::Result<FilesystemUsage> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "statvfs is only available on unix",
    ))
}

#[cfg(unix)]
fn as_u64<T>(value: T) -> u64
where
    u64: TryFrom<T>,
{
    u64::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{
        FilesystemUsage, LinuxTelemetry, NetSpeedWidget, PROC_MEMINFO, PROC_MOUNTS, PROC_NET_DEV,
        PROC_NET_ROUTE, PROC_STAT, StorageWidget, SystemStatsWidget, TelemetrySource,
        VIRTUAL_FILESYSTEMS, bytes_per_sec, parse_cpu_times, parse_meminfo, parse_nvidia_smi,
        register_telemetry_widgets, register_telemetry_widgets_with, unescape_mount_token,
    };
    use crate::WidgetRegistry;
    use iskele_core::widget::SystemStatsSnapshot;
    use iskele_core::{
        NetSpeedSnapshot, StorageMount, WidgetAction, WidgetId, WidgetProvider, WidgetSnapshot,
    };
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::io;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    #[derive(Clone)]
    struct Fixture {
        inner: Arc<FixtureInner>,
    }

    struct FixtureInner {
        files: Mutex<BTreeMap<String, String>>,
        usage: Mutex<HashMap<String, FilesystemUsage>>,
        nvidia_smi: Mutex<Option<String>>,
        smi_queries: Mutex<u32>,
        millis: Mutex<u64>,
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                inner: Arc::new(FixtureInner {
                    files: Mutex::new(BTreeMap::new()),
                    usage: Mutex::new(HashMap::new()),
                    nvidia_smi: Mutex::new(None),
                    smi_queries: Mutex::new(0),
                    millis: Mutex::new(0),
                }),
            }
        }

        fn file(&self, path: &str, contents: &str) {
            lock(&self.inner.files).insert(path.to_owned(), contents.to_owned());
        }

        fn usage(&self, mount_point: &str, total_bytes: u64, used_bytes: u64) {
            lock(&self.inner.usage).insert(
                mount_point.to_owned(),
                FilesystemUsage {
                    total_bytes,
                    used_bytes,
                },
            );
        }

        fn nvidia_smi(&self, text: &str) {
            *lock(&self.inner.nvidia_smi) = Some(text.to_owned());
        }

        fn set_millis(&self, millis: u64) {
            *lock(&self.inner.millis) = millis;
        }

        fn smi_queries(&self) -> u32 {
            *lock(&self.inner.smi_queries)
        }
    }

    impl TelemetrySource for Fixture {
        fn read_text(&self, path: &str) -> io::Result<String> {
            lock(&self.inner.files)
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_owned()))
        }

        fn list_dir(&self, path: &str) -> io::Result<Vec<String>> {
            let files = lock(&self.inner.files);
            let prefix = if path.ends_with('/') {
                path.to_owned()
            } else {
                format!("{path}/")
            };
            let mut names = BTreeSet::new();
            for key in files.keys() {
                let Some(rest) = key.strip_prefix(&prefix) else {
                    continue;
                };
                if let Some(name) = rest.split('/').next() {
                    if !name.is_empty() {
                        names.insert(name.to_owned());
                    }
                }
            }
            if names.is_empty() {
                return Err(io::Error::new(io::ErrorKind::NotFound, path.to_owned()));
            }
            Ok(names.into_iter().collect())
        }

        fn filesystem_usage(&self, mount_point: &str) -> io::Result<FilesystemUsage> {
            lock(&self.inner.usage)
                .get(mount_point)
                .copied()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, mount_point.to_owned()))
        }

        fn monotonic_millis(&self) -> u64 {
            *lock(&self.inner.millis)
        }

        fn nvidia_smi_query(&self) -> Option<String> {
            *lock(&self.inner.smi_queries) += 1;
            lock(&self.inner.nvidia_smi).clone()
        }
    }

    fn assert_close(actual: f32, expected: f32) {
        let delta = (actual - expected).abs();
        assert!(delta < 0.001, "expected {expected}, got {actual}");
    }

    fn assert_temp(actual: Option<f32>, expected: f32) {
        let Some(actual) = actual else {
            panic!("missing temperature, expected {expected}");
        };
        assert_close(actual, expected);
    }

    fn system_stats(widget: &mut SystemStatsWidget<Fixture>) -> SystemStatsSnapshot {
        match widget.poll_snapshot().expect("system stats") {
            WidgetSnapshot::SystemStats(snapshot) => snapshot,
            other => panic!("expected system stats, got {other:?}"),
        }
    }

    fn net_speed(widget: &mut NetSpeedWidget<Fixture>) -> NetSpeedSnapshot {
        match widget.poll_snapshot().expect("net speed") {
            WidgetSnapshot::NetSpeed(snapshot) => snapshot,
            other => panic!("expected net speed, got {other:?}"),
        }
    }

    fn storage(widget: &mut StorageWidget<Fixture>) -> Vec<StorageMount> {
        match widget.poll_snapshot().expect("storage") {
            WidgetSnapshot::Storage(snapshot) => snapshot.mounts,
            other => panic!("expected storage, got {other:?}"),
        }
    }

    fn base_stats() -> Fixture {
        let fixture = Fixture::new();
        fixture.file(PROC_STAT, "cpu 0 0 0 100 0 0 0 0\n");
        fixture.file(
            PROC_MEMINFO,
            "MemTotal:        2048 kB\nMemAvailable:    1024 kB\n",
        );
        fixture
    }

    #[test]
    fn cpu_percent_uses_the_aggregate_line() {
        let stat = "\
cpu  100 0 50 700 100 25 25 0 9 9
cpu0 1000 0 0 0 0 0 0 0
";
        let first = parse_cpu_times(stat).expect("first");
        assert_eq!(first.idle, 800);
        assert_eq!(first.total, 1000);

        let fixture = base_stats();
        fixture.file(
            PROC_STAT,
            "cpu  100 0 50 700 100 25 25 0\ncpu0 0 0 0 100 0 0 0 0\n",
        );
        let mut widget = SystemStatsWidget::new(fixture.clone());
        let first_poll = system_stats(&mut widget);
        assert_close(first_poll.cpu_percent, 0.0);
        assert_eq!(first_poll.memory_used_bytes, 1024 * 1024);
        assert_eq!(first_poll.memory_total_bytes, 2048 * 1024);

        fixture.file(
            PROC_STAT,
            "cpu  200 0 100 1200 200 50 50 0\ncpu0 0 0 0 100 0 0 0 0\n",
        );
        let second = system_stats(&mut widget);
        assert_close(second.cpu_percent, 25.0);
        assert!(second.cpu_temp_c.is_none());
        assert!(second.gpu_percent.is_none());
        assert!(second.gpu_temp_c.is_none());
    }

    #[test]
    fn cpu_percent_is_zero_when_counters_do_not_advance_or_reset() {
        let fixture = base_stats();
        let mut widget = SystemStatsWidget::new(fixture.clone());
        assert_close(system_stats(&mut widget).cpu_percent, 0.0);
        assert_close(system_stats(&mut widget).cpu_percent, 0.0);

        fixture.file(PROC_STAT, "cpu 0 0 0 10 0 0 0 0\n");
        assert_close(system_stats(&mut widget).cpu_percent, 0.0);
        fixture.file(PROC_STAT, "cpu 10 0 0 20 0 0 0 0\n");
        assert_close(system_stats(&mut widget).cpu_percent, 50.0);
    }

    #[test]
    fn meminfo_falls_back_without_memavailable_and_rejects_a_missing_total() {
        let (used, total) = parse_meminfo(
            "\
MemTotal: 1000 kB
MemFree: 100 kB
Buffers: 50 kB
Cached: 150 kB
SReclaimable: 50 kB
",
        )
        .expect("fallback");
        assert_eq!(used, 650 * 1024);
        assert_eq!(total, 1000 * 1024);

        let available = parse_meminfo(
            "\
MemTotal: 10000 kB
MemAvailable: 8000 kB
MemFree: 1000 kB
Buffers: 1000 kB
Cached: 1000 kB
SReclaimable: 1000 kB
",
        )
        .expect("available");
        assert_eq!(available.0, 2000 * 1024);

        let err = parse_meminfo("MemFree: 1 kB\n").expect_err("no total");
        assert!(err.to_string().contains(PROC_MEMINFO));
        let err = parse_meminfo("MemTotal: 10 kB\n").expect_err("no free");
        assert!(err.to_string().contains("failed to parse"));
    }

    #[test]
    fn malformed_or_missing_proc_files_fail_without_sticking() {
        let fixture = Fixture::new();
        let mut widget = SystemStatsWidget::new(fixture.clone());
        let missing = widget.poll_snapshot().expect_err("missing");
        assert!(missing.to_string().contains(PROC_STAT));

        fixture.file(PROC_STAT, "cpu not-a-number 0 0 0\n");
        fixture.file(PROC_MEMINFO, "MemTotal: 1 kB\nMemAvailable: 1 kB\n");
        let bad = widget.poll_snapshot().expect_err("malformed");
        assert!(bad.to_string().contains("failed to parse /proc/stat"));

        fixture.file(PROC_STAT, "cpu 0 0 100 0 0 0 0 0\n");
        assert_close(system_stats(&mut widget).cpu_percent, 0.0);
        fixture.file(PROC_STAT, "cpu 50 0 100 0 0 0 0 0\n");
        assert_close(system_stats(&mut widget).cpu_percent, 100.0);
    }

    #[test]
    fn cpu_temp_prefers_package_then_hottest_core_then_thermal_zone() {
        let fixture = base_stats();
        fixture.file("/sys/class/hwmon/hwmon0/name", "nvme\n");
        fixture.file("/sys/class/hwmon/hwmon0/temp1_input", "30000\n");
        fixture.file("/sys/class/hwmon/hwmon1/name", "coretemp\n");
        fixture.file("/sys/class/hwmon/hwmon1/temp1_input", "47000\n");
        fixture.file("/sys/class/hwmon/hwmon1/temp1_label", "Package id 0\n");
        fixture.file("/sys/class/hwmon/hwmon1/temp2_input", "80000\n");
        fixture.file("/sys/class/hwmon/hwmon1/temp2_label", "Core 0\n");
        fixture.file("/sys/class/thermal/thermal_zone0/type", "x86_pkg_temp\n");
        fixture.file("/sys/class/thermal/thermal_zone0/temp", "12000\n");
        let mut widget = SystemStatsWidget::new(fixture);
        assert_temp(system_stats(&mut widget).cpu_temp_c, 47.0);

        let cores = base_stats();
        cores.file("/sys/class/hwmon/hwmon0/name", "coretemp\n");
        cores.file("/sys/class/hwmon/hwmon0/temp1_input", "40000\n");
        cores.file("/sys/class/hwmon/hwmon0/temp1_label", "Core 0\n");
        cores.file("/sys/class/hwmon/hwmon0/temp2_input", "70000\n");
        cores.file("/sys/class/hwmon/hwmon0/temp2_label", "Core 1\n");
        let mut widget = SystemStatsWidget::new(cores);
        assert_temp(system_stats(&mut widget).cpu_temp_c, 70.0);

        let tdie = base_stats();
        tdie.file("/sys/class/hwmon/hwmon0/name", "k10temp\n");
        tdie.file("/sys/class/hwmon/hwmon0/temp1_input", "65000\n");
        tdie.file("/sys/class/hwmon/hwmon0/temp1_label", "Tctl\n");
        tdie.file("/sys/class/hwmon/hwmon0/temp2_input", "55000\n");
        tdie.file("/sys/class/hwmon/hwmon0/temp2_label", "Tdie\n");
        let mut widget = SystemStatsWidget::new(tdie);
        assert_temp(system_stats(&mut widget).cpu_temp_c, 55.0);

        let thermal = base_stats();
        thermal.file("/sys/class/hwmon/hwmon0/name", "coretemp\n");
        thermal.file("/sys/class/hwmon/hwmon0/temp1_input", "200000\n");
        thermal.file("/sys/class/hwmon/hwmon0/temp1_label", "Package id 0\n");
        thermal.file("/sys/class/thermal/thermal_zone1/type", "acpitz\n");
        thermal.file("/sys/class/thermal/thermal_zone1/temp", "30000\n");
        thermal.file("/sys/class/thermal/thermal_zone0/type", "x86_pkg_temp\n");
        thermal.file("/sys/class/thermal/thermal_zone0/temp", "41000\n");
        let mut widget = SystemStatsWidget::new(thermal);
        assert_temp(system_stats(&mut widget).cpu_temp_c, 41.0);
    }

    #[test]
    fn gpu_sysfs_prefers_edge_temp_and_skips_nvidia_smi() {
        let fixture = base_stats();
        fixture.file("/sys/class/drm/card0/device/vendor", "0x8086\n");
        fixture.file("/sys/class/drm/card1/device/gpu_busy_percent", "15\n");
        fixture.file(
            "/sys/class/drm/card1/device/hwmon/hwmon0/temp1_input",
            "88000\n",
        );
        fixture.file(
            "/sys/class/drm/card1/device/hwmon/hwmon0/temp1_label",
            "junction\n",
        );
        fixture.file(
            "/sys/class/drm/card1/device/hwmon/hwmon0/temp2_input",
            "61000\n",
        );
        fixture.file(
            "/sys/class/drm/card1/device/hwmon/hwmon0/temp2_label",
            "edge\n",
        );
        fixture.file("/sys/class/drm/card1-HDMI-A-1/status", "connected\n");
        fixture.file("/sys/class/hwmon/hwmon3/name", "nvidia\n");
        fixture.file("/sys/class/hwmon/hwmon3/temp1_input", "99000\n");
        fixture.nvidia_smi("99, 99\n");
        let mut widget = SystemStatsWidget::new(fixture.clone());
        let snapshot = system_stats(&mut widget);
        assert_temp(snapshot.gpu_percent, 15.0);
        assert_temp(snapshot.gpu_temp_c, 61.0);
        assert_eq!(fixture.smi_queries(), 0);
    }

    #[test]
    fn gpu_nvidia_smi_fills_only_missing_fields() {
        let percent_only = base_stats();
        percent_only.file("/sys/class/drm/card0/device/gpu_busy_percent", "10\n");
        percent_only.nvidia_smi("99, 70\n");
        let mut widget = SystemStatsWidget::new(percent_only.clone());
        let snapshot = system_stats(&mut widget);
        assert_temp(snapshot.gpu_percent, 10.0);
        assert_temp(snapshot.gpu_temp_c, 70.0);
        assert_eq!(percent_only.smi_queries(), 1);

        let smi_only = base_stats();
        smi_only.nvidia_smi("[N/A], 44\n");
        let mut widget = SystemStatsWidget::new(smi_only.clone());
        let snapshot = system_stats(&mut widget);
        assert!(snapshot.gpu_percent.is_none());
        assert_temp(snapshot.gpu_temp_c, 44.0);

        let empty = parse_nvidia_smi("\n");
        assert_eq!(empty.0, None);
        assert_eq!(empty.1, None);
        let na = parse_nvidia_smi("[N/A], [N/A]\n");
        assert_eq!(na.0, None);
        assert_eq!(na.1, None);
    }

    #[test]
    fn gpu_hwmon_chip_supplies_temperature_when_drm_has_none() {
        let fixture = base_stats();
        fixture.file("/sys/class/hwmon/hwmon0/name", "amdgpu\n");
        fixture.file("/sys/class/hwmon/hwmon0/temp1_input", "58000\n");
        fixture.file("/sys/class/hwmon/hwmon0/temp1_label", "edge\n");
        fixture.nvidia_smi("33, 99\n");
        let mut widget = SystemStatsWidget::new(fixture.clone());
        let snapshot = system_stats(&mut widget);
        assert_temp(snapshot.gpu_percent, 33.0);
        assert_temp(snapshot.gpu_temp_c, 58.0);
        assert_eq!(fixture.smi_queries(), 1);
    }

    fn route_table() -> &'static str {
        "\
Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT
eth0 00000000 0100A8C0 0003 0 0 100 00000000 0 0 0
wlan0 00000000 0101A8C0 0003 0 0 600 00000000 0 0 0
eth0 0000A8C0 00000000 0001 0 0 100 00FFFFFF 0 0 0
"
    }

    fn net_dev(eth_rx: u64, eth_tx: u64, wifi_rx: u64, wifi_tx: u64) -> String {
        format!(
            "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 999999 0 0 0 0 0 0 0 999999 0 0 0 0 0 0 0
  eth0: {eth_rx} 0 0 0 0 0 0 0 {eth_tx} 0 0 0 0 0 0 0
 wlan0: {wifi_rx} 0 0 0 0 0 0 0 {wifi_tx} 0 0 0 0 0 0 0
"
        )
    }

    #[test]
    fn net_speed_is_the_byte_delta_of_the_up_default_route() {
        let fixture = Fixture::new();
        fixture.file(PROC_NET_DEV, &net_dev(1_000, 2_000, 9_000, 9_000));
        fixture.file(PROC_NET_ROUTE, route_table());
        fixture.file("/sys/class/net/eth0/operstate", "up\n");
        fixture.file("/sys/class/net/wlan0/operstate", "up\n");
        fixture.set_millis(0);
        let mut widget = NetSpeedWidget::new(fixture.clone());
        assert_eq!(
            net_speed(&mut widget),
            NetSpeedSnapshot {
                interface: "eth0".to_owned(),
                rx_bytes_per_sec: 0,
                tx_bytes_per_sec: 0,
                connected: true,
            }
        );

        fixture.set_millis(1_000);
        fixture.file(PROC_NET_DEV, &net_dev(6_000, 4_000, 50_000, 50_000));
        assert_eq!(
            net_speed(&mut widget),
            NetSpeedSnapshot {
                interface: "eth0".to_owned(),
                rx_bytes_per_sec: 5_000,
                tx_bytes_per_sec: 2_000,
                connected: true,
            }
        );
    }

    #[test]
    fn net_speed_falls_back_when_the_default_route_is_down() {
        let fixture = Fixture::new();
        fixture.file(PROC_NET_DEV, &net_dev(50_000, 50_000, 100, 100));
        fixture.file(PROC_NET_ROUTE, route_table());
        fixture.file("/sys/class/net/eth0/operstate", "down\n");
        fixture.file("/sys/class/net/wlan0/operstate", "up\n");
        let mut widget = NetSpeedWidget::new(fixture.clone());
        let snapshot = net_speed(&mut widget);
        assert_eq!(snapshot.interface, "wlan0");
        assert!(snapshot.connected);

        fixture.file("/sys/class/net/wlan0/operstate", "down\n");
        let down = net_speed(&mut widget);
        assert_eq!(down.interface, "eth0");
        assert!(!down.connected);
    }

    #[test]
    fn net_speed_without_a_route_uses_the_up_interface() {
        let fixture = Fixture::new();
        fixture.file(PROC_NET_DEV, &net_dev(10, 10, 80, 20));
        fixture.file("/sys/class/net/eth0/operstate", "down\n");
        fixture.file("/sys/class/net/wlan0/operstate", "unknown\n");
        let mut widget = NetSpeedWidget::new(fixture.clone());
        let snapshot = net_speed(&mut widget);
        assert_eq!(snapshot.interface, "wlan0");
        assert!(snapshot.connected);

        let loopback = Fixture::new();
        loopback.file(PROC_NET_DEV, "lo: 10 0 0 0 0 0 0 0 10 0 0 0 0 0 0 0\n");
        let mut widget = NetSpeedWidget::new(loopback);
        let snapshot = net_speed(&mut widget);
        assert_eq!(snapshot.interface, "");
        assert!(!snapshot.connected);
        assert_eq!(snapshot.rx_bytes_per_sec, 0);
    }

    #[test]
    fn net_speed_keeps_the_baseline_when_time_does_not_advance() {
        let fixture = Fixture::new();
        fixture.file(PROC_NET_DEV, &net_dev(1_000, 0, 0, 0));
        fixture.file("/sys/class/net/eth0/operstate", "up\n");
        fixture.set_millis(1_000);
        let mut widget = NetSpeedWidget::new(fixture.clone());
        assert_eq!(net_speed(&mut widget).rx_bytes_per_sec, 0);

        fixture.file(PROC_NET_DEV, &net_dev(3_000, 0, 0, 0));
        assert_eq!(net_speed(&mut widget).rx_bytes_per_sec, 0);

        fixture.set_millis(2_000);
        fixture.file(PROC_NET_DEV, &net_dev(3_000, 0, 0, 0));
        assert_eq!(net_speed(&mut widget).rx_bytes_per_sec, 2_000);

        fixture.set_millis(3_000);
        fixture.file(PROC_NET_DEV, &net_dev(1_000, 0, 0, 0));
        assert_eq!(net_speed(&mut widget).rx_bytes_per_sec, 0);
        fixture.set_millis(4_000);
        fixture.file(PROC_NET_DEV, &net_dev(2_500, 0, 0, 0));
        assert_eq!(net_speed(&mut widget).rx_bytes_per_sec, 1_500);
    }

    #[test]
    fn bytes_per_sec_rounds_to_nearest_and_ignores_a_zero_interval() {
        assert_eq!(bytes_per_sec(0, 1, 2_000), 1);
        assert_eq!(bytes_per_sec(0, 1, 3_000), 0);
        assert_eq!(bytes_per_sec(0, 100, 3_000), 33);
        assert_eq!(bytes_per_sec(5, 4, 1_000), 0);
        assert_eq!(bytes_per_sec(0, 50, 0), 0);
    }

    #[test]
    fn storage_filters_virtual_filesystems_and_unescapes_mounts() {
        let fixture = Fixture::new();
        fixture.file(
            PROC_MOUNTS,
            "\
rootfs / rootfs rw 0 0
sysfs /sys sysfs rw 0 0
proc /proc proc rw 0 0
udev /dev devtmpfs rw 0 0
tmpfs /run tmpfs rw 0 0
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
/dev/nvme0n1p1 /boot/efi vfat rw 0 0
tmpfs /tmp tmpfs rw 0 0
/dev/sda1 /mnt/Data\\040Disk ext4 rw 0 0
/dev/sdb1 /mnt/Data\\040Disk ext4 rw 0 0
/dev/sdc1 /media/usb fuseblk rw 0 0
/dev/loop1 /snap/firefox/1 squashfs ro 0 0
server:/export /mnt/nfs nfs4 rw 0 0
overlay /overlay overlay rw 0 0
",
        );
        fixture.usage("/", 1_000, 400);
        fixture.usage("/boot/efi", 200, 50);
        fixture.usage("/run", 10, 1);
        fixture.usage("/mnt/Data Disk", 5_000, 1_250);
        fixture.usage("/media/usb", 80, 80);
        fixture.usage("/snap/firefox/1", 90, 90);
        fixture.usage("/mnt/nfs", 70, 70);
        fixture.usage("/tmp", 1, 1);
        fixture.usage("/nowhere", 1, 2);
        let mut widget = StorageWidget::new(fixture);
        assert_eq!(
            storage(&mut widget),
            vec![
                StorageMount {
                    mount_point: "/".to_owned(),
                    label: "Root".to_owned(),
                    used_bytes: 400,
                    total_bytes: 1_000,
                },
                StorageMount {
                    mount_point: "/boot/efi".to_owned(),
                    label: "efi".to_owned(),
                    used_bytes: 50,
                    total_bytes: 200,
                },
                StorageMount {
                    mount_point: "/mnt/Data Disk".to_owned(),
                    label: "Data Disk".to_owned(),
                    used_bytes: 1_250,
                    total_bytes: 5_000,
                },
                StorageMount {
                    mount_point: "/media/usb".to_owned(),
                    label: "usb".to_owned(),
                    used_bytes: 80,
                    total_bytes: 80,
                },
            ]
        );
    }

    #[test]
    fn storage_skips_failed_and_empty_usage_and_decodes_utf8() {
        let fixture = Fixture::new();
        fixture.file(
            PROC_MOUNTS,
            "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /mnt/gone btrfs rw 0 0\n/dev/sdc1 /mnt/zero xfs rw 0 0\n",
        );
        fixture.usage("/", 10, 4);
        fixture.usage("/mnt/zero", 0, 0);
        let mut widget = StorageWidget::new(fixture);
        let mounts = storage(&mut widget);
        assert_eq!(mounts.len(), 1);
        assert_eq!(mounts[0].mount_point, "/");

        assert_eq!(unescape_mount_token("Data\\040Disk"), "Data Disk");
        assert_eq!(unescape_mount_token("caf\\303\\251"), "café");
        assert!(VIRTUAL_FILESYSTEMS.binary_search(&"tmpfs").is_ok());
        assert!(VIRTUAL_FILESYSTEMS.binary_search(&"ext4").is_err());
        let mut sorted = VIRTUAL_FILESYSTEMS.to_vec();
        sorted.sort_unstable();
        assert_eq!(VIRTUAL_FILESYSTEMS, sorted.as_slice());
    }

    #[test]
    fn providers_reject_actions_and_share_one_fixture() {
        let fixture = base_stats();
        fixture.file(PROC_NET_DEV, &net_dev(100, 40, 0, 0));
        fixture.file("/sys/class/net/eth0/operstate", "up\n");
        fixture.file(PROC_MOUNTS, "/dev/nvme0n1p2 / ext4 rw 0 0\n");
        fixture.usage("/", 2_000, 500);
        fixture.set_millis(0);

        let mut registry = WidgetRegistry::new();
        register_telemetry_widgets_with(&mut registry, fixture.clone());
        let mut ids = registry.registered_ids();
        ids.sort_by_key(|id| format!("{id:?}"));
        assert_eq!(
            ids,
            vec![WidgetId::NetSpeed, WidgetId::Storage, WidgetId::SystemStats,]
        );

        let err = registry
            .dispatch(WidgetId::SystemStats, WidgetAction::RefreshWeather)
            .expect_err("system stats action");
        assert!(err.to_string().contains("system stats"));
        let err = registry
            .dispatch(WidgetId::NetSpeed, WidgetAction::ToggleWifi)
            .expect_err("net action");
        assert!(err.to_string().contains("net speed"));
        let err = registry
            .dispatch(WidgetId::Storage, WidgetAction::MediaPlayPause)
            .expect_err("storage action");
        assert!(err.to_string().contains("storage"));

        match registry.poll(WidgetId::Storage).expect("storage") {
            WidgetSnapshot::Storage(snapshot) => {
                assert_eq!(snapshot.mounts.len(), 1);
                assert_eq!(snapshot.mounts[0].label, "Root");
                assert_eq!(snapshot.mounts[0].used_bytes, 500);
            }
            other => panic!("expected storage, got {other:?}"),
        }
        match registry
            .poll(WidgetId::SystemStats)
            .expect("stats baseline")
        {
            WidgetSnapshot::SystemStats(snapshot) => assert_close(snapshot.cpu_percent, 0.0),
            other => panic!("expected system stats, got {other:?}"),
        }
        match registry.poll(WidgetId::NetSpeed).expect("net baseline") {
            WidgetSnapshot::NetSpeed(snapshot) => {
                assert_eq!(snapshot.rx_bytes_per_sec, 0);
                assert_eq!(snapshot.tx_bytes_per_sec, 0);
            }
            other => panic!("expected net speed, got {other:?}"),
        }

        fixture.file(PROC_STAT, "cpu 25 0 0 175 0 0 0 0\n");
        fixture.file(PROC_NET_DEV, &net_dev(1_100, 540, 0, 0));
        fixture.set_millis(2_000);
        match registry.poll(WidgetId::SystemStats).expect("stats") {
            WidgetSnapshot::SystemStats(snapshot) => assert_close(snapshot.cpu_percent, 25.0),
            other => panic!("expected system stats, got {other:?}"),
        }
        match registry.poll(WidgetId::NetSpeed).expect("net") {
            WidgetSnapshot::NetSpeed(snapshot) => {
                assert_eq!(snapshot.interface, "eth0");
                assert_eq!(snapshot.rx_bytes_per_sec, 500);
                assert_eq!(snapshot.tx_bytes_per_sec, 250);
                assert!(snapshot.connected);
            }
            other => panic!("expected net speed, got {other:?}"),
        }
    }

    #[test]
    fn register_telemetry_widgets_installs_the_linux_providers() {
        let mut registry = WidgetRegistry::new();
        register_telemetry_widgets(&mut registry);
        let mut ids = registry.registered_ids();
        ids.sort_by_key(|id| format!("{id:?}"));
        assert_eq!(
            ids,
            vec![WidgetId::NetSpeed, WidgetId::Storage, WidgetId::SystemStats,]
        );
        let earlier = LinuxTelemetry.monotonic_millis();
        let later = LinuxTelemetry.monotonic_millis();
        assert!(later >= earlier);
    }

    #[cfg(unix)]
    #[test]
    fn linux_statvfs_total_matches_coreutils_and_missing_paths_fail() {
        let usage = LinuxTelemetry.filesystem_usage("/").expect("statvfs root");
        assert!(usage.total_bytes > 0);
        assert!(usage.used_bytes <= usage.total_bytes);

        let output = std::process::Command::new("stat")
            .args(["-f", "-c", "%S %b", "/"])
            .output()
            .expect("coreutils stat");
        assert!(output.status.success(), "stat -f failed");
        let text = String::from_utf8(output.stdout).expect("utf8");
        let mut parts = text.split_whitespace();
        let frsize: u64 = parts.next().expect("frsize").parse().expect("frsize");
        let blocks: u64 = parts.next().expect("blocks").parse().expect("blocks");
        assert_eq!(usage.total_bytes, blocks.saturating_mul(frsize));

        let missing = LinuxTelemetry.filesystem_usage("/no/such/iskele/mount-point");
        assert!(missing.is_err());
    }
}
