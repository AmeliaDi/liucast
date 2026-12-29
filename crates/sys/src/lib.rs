use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use liucast_hal::{Clock, Environment, FileSystem, GpuInfo, HalError, Paths, Target};

pub struct StdClock {
    origin: Instant,
}

impl StdClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for StdClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for StdClock {
    fn now_ns(&self) -> u64 {
        self.origin.elapsed().as_nanos() as u64
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[derive(Default)]
pub struct StdFileSystem;

impl FileSystem for StdFileSystem {
    fn read(&self, path: &Path) -> Result<Vec<u8>, HalError> {
        std::fs::read(path).map_err(|error| HalError::Io(error.to_string()))
    }

    fn write(&self, path: &Path, data: &[u8]) -> Result<(), HalError> {
        std::fs::write(path, data).map_err(|error| HalError::Io(error.to_string()))
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), HalError> {
        std::fs::create_dir_all(path).map_err(|error| HalError::Io(error.to_string()))
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), HalError> {
        std::fs::rename(from, to).map_err(|error| HalError::Io(error.to_string()))
    }

    fn remove_file(&self, path: &Path) -> Result<(), HalError> {
        std::fs::remove_file(path).map_err(|error| HalError::Io(error.to_string()))
    }

    fn metadata_len(&self, path: &Path) -> Result<u64, HalError> {
        std::fs::metadata(path)
            .map(|metadata| metadata.len())
            .map_err(|error| HalError::Io(error.to_string()))
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
}

pub struct SystemPaths;

impl Paths for SystemPaths {
    fn home_dir(&self) -> Option<PathBuf> {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
    }

    fn config_dir(&self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .or_else(|| self.home_dir().map(|home| home.join("AppData/Roaming")))
        }
        #[cfg(not(target_os = "windows"))]
        {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| self.home_dir().map(|home| home.join(".config")))
        }
    }

    fn cache_dir(&self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(|| self.home_dir().map(|home| home.join("AppData/Local")))
        }
        #[cfg(not(target_os = "windows"))]
        {
            std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| self.home_dir().map(|home| home.join(".cache")))
        }
    }

    fn videos_dir(&self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            known_folder_videos().or_else(|| self.home_dir().map(|home| home.join("Videos")))
        }
        #[cfg(not(target_os = "windows"))]
        {
            std::env::var_os("XDG_VIDEOS_DIR")
                .map(PathBuf::from)
                .or_else(|| self.home_dir().map(|home| home.join("Videos")))
        }
    }

    fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }
}

#[cfg(target_os = "windows")]
// TODO(opt-hw): per-call UTF-16 shell/COM FFI is fine for startup; reuse the
// resolved path and avoid COM calls in frame/UI loops.
fn known_folder_videos() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // FOLDERID_Videos = {18989B1D-99B5-455B-841C-AB7C74E4DDFC}
    const FOLDERID_VIDEOS: Guid = Guid {
        data1: 0x1898_9b1d,
        data2: 0x99b5,
        data3: 0x455b,
        data4: [0x84, 0x1c, 0xab, 0x7c, 0x74, 0xe4, 0xdd, 0xfc],
    };

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            folder_id: *const Guid,
            flags: u32,
            token: *mut c_void,
            path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(memory: *mut c_void);
    }

    let mut raw_path: *mut u16 = std::ptr::null_mut();
    // SAFETY: FOLDERID_VIDEOS is a valid static GUID, token is null (current
    // user), and raw_path points to writable storage for the returned pointer.
    let status =
        unsafe { SHGetKnownFolderPath(&FOLDERID_VIDEOS, 0, std::ptr::null_mut(), &mut raw_path) };
    if status != 0 || raw_path.is_null() {
        return None;
    }

    let mut len = 0;
    // SAFETY: raw_path is a NUL-terminated UTF-16 string allocated by the shell.
    while unsafe { *raw_path.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: raw_path is valid for len elements.
    let slice = unsafe { std::slice::from_raw_parts(raw_path, len) };
    let path = PathBuf::from(std::ffi::OsString::from_wide(slice));
    // SAFETY: raw_path was allocated by SHGetKnownFolderPath.
    unsafe { CoTaskMemFree(raw_path.cast()) };
    Some(path)
}

pub struct SystemEnvironment;

impl Environment for SystemEnvironment {
    fn get(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn set_current_dir(&self, path: &Path) -> Result<(), HalError> {
        std::env::set_current_dir(path).map_err(|error| HalError::Io(error.to_string()))
    }

    fn current_dir(&self) -> Result<PathBuf, HalError> {
        std::env::current_dir().map_err(|error| HalError::Io(error.to_string()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpuFeatures {
    pub avx2: bool,
    pub avx512f: bool,
    pub neon: bool,
}

impl CpuFeatures {
    // TODO(opt-hw): detect CPUID once and cache the result; the current helper is
    // correct for target-specific code but should not run per frame.
    pub fn detect() -> Self {
        let (avx2, avx512f) = x86_features();
        Self {
            avx2,
            avx512f,
            neon: cfg!(target_arch = "aarch64") && cfg!(target_feature = "neon"),
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn x86_features() -> (bool, bool) {
    (
        std::is_x86_feature_detected!("avx2"),
        std::is_x86_feature_detected!("avx512f"),
    )
}

#[cfg(not(target_arch = "x86_64"))]
fn x86_features() -> (bool, bool) {
    (false, false)
}

// TODO(opt-hw): sysfs discovery is filesystem-bound; avoid rescanning on the
// UI path and cache by device/driver before considering native ioctl probes.
pub fn detect_gpus() -> Result<Vec<GpuInfo>, HalError> {
    #[cfg(target_os = "linux")]
    {
        let mut gpus = Vec::new();
        let entries = match std::fs::read_dir("/sys/class/drm") {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(gpus),
            Err(error) => return Err(HalError::Io(error.to_string())),
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("card") || name[4..].parse::<u32>().is_err() {
                continue;
            }
            let device_path = entry.path().join("device");
            let (Some(vendor_id), Some(device_id)) = (
                read_hex_u16(device_path.join("vendor")),
                read_hex_u16(device_path.join("device")),
            ) else {
                continue;
            };
            let driver = std::fs::read_link(device_path.join("driver"))
                .ok()
                .and_then(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                });
            let vendor = match vendor_id {
                0x10de => "NVIDIA",
                0x1002 => "AMD",
                0x8086 => "Intel",
                _ => "Unknown",
            }
            .to_string();
            gpus.push(GpuInfo {
                vendor_id,
                device_id,
                vendor,
                driver,
                card: name,
            });
        }
        gpus.sort_by(|left, right| left.card.cmp(&right.card));
        Ok(gpus)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(HalError::Unsupported("GPU enumeration on this OS"))
    }
}

#[cfg(target_os = "linux")]
fn read_hex_u16(path: impl AsRef<Path>) -> Option<u16> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    let value = trimmed.strip_prefix("0x").unwrap_or(trimmed);
    u16::from_str_radix(value, 16).ok()
}

pub const fn target_info() -> Target {
    Target::current()
}

/// Reads cumulative CPU busy/total ticks. Linux parses `/proc/stat`; Windows
/// queries `GetSystemTimes`; other targets report `None`.
#[cfg(target_os = "linux")]
fn cpu_times() -> Option<(u64, u64)> {
    let raw = std::fs::read_to_string("/proc/stat").ok()?;
    let line = raw.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let mut values = [0u64; 8];
    for (index, field) in fields.take(8).enumerate() {
        values[index] = field.parse().ok()?;
    }
    // user nice system idle iowait irq softirq steal
    let idle = values[3].saturating_add(values[4]);
    let total: u64 = values.iter().sum();
    Some((total.saturating_sub(idle), total))
}

#[cfg(target_os = "windows")]
fn cpu_times() -> Option<(u64, u64)> {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    impl FileTime {
        const fn zero() -> Self {
            Self { low: 0, high: 0 }
        }
        fn ticks(&self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }
    let mut idle = FileTime::zero();
    let mut kernel = FileTime::zero();
    let mut user = FileTime::zero();
    // SAFETY: all three pointers reference valid, writable FileTime values.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    let idle = idle.ticks();
    let total = kernel.ticks().saturating_add(user.ticks());
    Some((total.saturating_sub(idle), total))
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn cpu_times() -> Option<(u64, u64)> {
    None
}

/// Instantaneous CPU load percentage from the delta between the previous and
/// current cumulative tick counters. The first call returns `None` because
/// there is no baseline yet.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn cpu_load_percent() -> Option<f32> {
    use std::sync::Mutex;
    static PREVIOUS: Mutex<Option<(u64, u64)>> = Mutex::new(None);
    let current = cpu_times()?;
    let mut previous = PREVIOUS.lock().ok()?;
    let load = match *previous {
        Some((busy, total)) => {
            let delta_total = current.1.saturating_sub(total);
            let delta_busy = current.0.saturating_sub(busy);
            if delta_total == 0 {
                Some(0.0)
            } else {
                Some((delta_busy as f32 / delta_total as f32 * 100.0).clamp(0.0, 100.0))
            }
        }
        None => None,
    };
    *previous = Some(current);
    load
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn cpu_load_percent() -> Option<f32> {
    None
}

/// Resident set size of the current process in kilobytes. Linux parses
/// `VmRSS` from `/proc/self/status`; other targets report `None` until a
/// native equivalent is wired.
// TODO(opt-hw): reading `/proc/self/status` allocates a string per sample;
// callers should poll at ~1 Hz and a future HAL could use a cached fd.
pub fn rss_kb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                return rest
                    .split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<u64>().ok());
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Used and total VRAM of the largest DRM card in bytes, read from sysfs.
/// Returns `None` when no driver exposes `mem_info_vram_used/total` (for
/// example integrated GPUs sharing system memory).
// TODO(opt-hw): scan `/sys/class/drm/card*/device` once and cache the chosen
// card; a dual-GPU host should report the VRAM of the encoder GPU selected in
// the hardware profile instead of the largest total.
pub fn vram_used_total_bytes() -> Option<(u64, u64)> {
    #[cfg(target_os = "linux")]
    {
        let mut best: Option<(u64, u64)> = None;
        let entries = std::fs::read_dir("/sys/class/drm").ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !name.starts_with("card") || name.contains('-') {
                continue;
            }
            let device = entry.path().join("device");
            let Some(total) = read_u64(&device.join("mem_info_vram_total")) else {
                continue;
            };
            if total == 0 {
                continue;
            }
            let used = read_u64(&device.join("mem_info_vram_used")).unwrap_or(0);
            if best.is_none_or(|(_, best_total)| total > best_total) {
                best = Some((used, total));
            }
        }
        best
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
fn read_u64(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_clock_are_available() {
        let clock = StdClock::new();
        let before = clock.now_ns();
        clock.sleep(Duration::from_millis(1));
        assert!(clock.now_ns() >= before);
        assert!(!SystemPaths.temp_dir().as_os_str().is_empty());
    }

    #[test]
    fn rss_and_vram_samples_are_sane_when_available() {
        // The current process always has a resident footprint on Linux.
        #[cfg(target_os = "linux")]
        assert!(rss_kb().is_some_and(|kb| kb > 0), "rss missing on Linux");
        if let Some((used, total)) = vram_used_total_bytes() {
            assert!(total > 0, "vram total must be positive");
            assert!(used <= total, "vram used {used} exceeds total {total}");
        }
    }

    #[test]
    fn cpu_features_are_consistent_with_arch() {
        let features = CpuFeatures::detect();
        if cfg!(target_arch = "x86_64") {
            assert!(!features.neon);
        } else if cfg!(target_arch = "aarch64") {
            assert!(!features.avx2);
            assert!(!features.avx512f);
        }
    }

    #[test]
    fn target_matches_compile_cfg() {
        let target = target_info();
        if cfg!(target_os = "linux") {
            assert_eq!(target.os, liucast_hal::Os::Linux);
        }
        if cfg!(target_arch = "x86_64") {
            assert_eq!(target.arch, liucast_hal::Arch::X86_64);
        }
    }

    #[test]
    fn cpu_load_is_a_bounded_percentage_once_a_baseline_exists() {
        // First call records the baseline; a second call (after a tiny sleep
        // so /proc/stat and the clock advance) yields a bounded percentage.
        let _ = cpu_load_percent();
        std::thread::sleep(Duration::from_millis(15));
        if let Some(load) = cpu_load_percent() {
            assert!((0.0..=100.0).contains(&load), "load out of range: {load}");
        }
    }
}
