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
}
