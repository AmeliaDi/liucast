use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Os {
    Linux,
    Windows,
    MacOS,
    Unknown,
}

impl Os {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::MacOS => "macos",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Arch {
    X86_64,
    Aarch64,
    Unknown,
}

impl Arch {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Target {
    pub os: Os,
    pub arch: Arch,
}

impl Target {
    pub const fn current() -> Self {
        Self {
            os: if cfg!(target_os = "linux") {
                Os::Linux
            } else if cfg!(target_os = "windows") {
                Os::Windows
            } else if cfg!(target_os = "macos") {
                Os::MacOS
            } else {
                Os::Unknown
            },
            arch: if cfg!(target_arch = "x86_64") {
                Arch::X86_64
            } else if cfg!(target_arch = "aarch64") {
                Arch::Aarch64
            } else {
                Arch::Unknown
            },
        }
    }

    pub const fn triple(self) -> &'static str {
        match (self.os, self.arch) {
            (Os::Linux, Arch::X86_64) => "x86_64-unknown-linux-gnu",
            (Os::Linux, Arch::Aarch64) => "aarch64-unknown-linux-gnu",
            (Os::Windows, Arch::X86_64) => "x86_64-pc-windows-msvc",
            (Os::Windows, Arch::Aarch64) => "aarch64-pc-windows-msvc",
            _ => "unknown",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HalError {
    Unsupported(&'static str),
    NotFound(PathBuf),
    InvalidInput(String),
    Io(String),
    Backend(String),
}

impl fmt::Display for HalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(feature) => write!(f, "unsupported: {feature}"),
            Self::NotFound(path) => write!(f, "not found: {}", path.display()),
            Self::InvalidInput(message) => write!(f, "invalid input: {message}"),
            Self::Io(message) => write!(f, "I/O error: {message}"),
            Self::Backend(message) => write!(f, "backend error: {message}"),
        }
    }
}

impl std::error::Error for HalError {}

pub trait Clock {
    fn now_ns(&self) -> u64;
    fn sleep(&self, duration: Duration);
}

pub trait FileSystem {
    fn read(&self, path: &Path) -> Result<Vec<u8>, HalError>;
    fn write(&self, path: &Path, data: &[u8]) -> Result<(), HalError>;
    fn create_dir_all(&self, path: &Path) -> Result<(), HalError>;
    fn rename(&self, from: &Path, to: &Path) -> Result<(), HalError>;
    fn remove_file(&self, path: &Path) -> Result<(), HalError>;
    fn metadata_len(&self, path: &Path) -> Result<u64, HalError>;
    fn exists(&self, path: &Path) -> bool;
}

pub trait Paths {
    fn home_dir(&self) -> Option<PathBuf>;
    fn config_dir(&self) -> Option<PathBuf>;
    fn cache_dir(&self) -> Option<PathBuf>;
    fn videos_dir(&self) -> Option<PathBuf>;
    fn temp_dir(&self) -> PathBuf;
}

pub trait Environment {
    fn get(&self, name: &str) -> Option<String>;
    fn set_current_dir(&self, path: &Path) -> Result<(), HalError>;
    fn current_dir(&self) -> Result<PathBuf, HalError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GpuInfo {
    pub vendor_id: u16,
    pub device_id: u16,
    pub vendor: String,
    pub driver: Option<String>,
    pub card: String,
}

#[derive(Default)]
pub struct MemoryClock {
    now_ns: Mutex<u64>,
}

impl MemoryClock {
    pub fn new(now_ns: u64) -> Self {
        Self {
            now_ns: Mutex::new(now_ns),
        }
    }
}

impl Clock for MemoryClock {
    fn now_ns(&self) -> u64 {
        *self.now_ns.lock().expect("clock lock")
    }

    fn sleep(&self, duration: Duration) {
        let mut now = self.now_ns.lock().expect("clock lock");
        *now = now.saturating_add(duration.as_nanos() as u64);
    }
}

#[derive(Default)]
pub struct MemoryFileSystem {
    files: Mutex<BTreeMap<PathBuf, Vec<u8>>>,
    directories: Mutex<Vec<PathBuf>>,
}

impl FileSystem for MemoryFileSystem {
    fn read(&self, path: &Path) -> Result<Vec<u8>, HalError> {
        self.files
            .lock()
            .expect("fs lock")
            .get(path)
            .cloned()
            .ok_or_else(|| HalError::NotFound(path.to_path_buf()))
    }

    fn write(&self, path: &Path, data: &[u8]) -> Result<(), HalError> {
        self.files
            .lock()
            .expect("fs lock")
            .insert(path.to_path_buf(), data.to_vec());
        Ok(())
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), HalError> {
        self.directories
            .lock()
            .expect("fs lock")
            .push(path.to_path_buf());
        Ok(())
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), HalError> {
        let data = self
            .files
            .lock()
            .expect("fs lock")
            .remove(from)
            .ok_or_else(|| HalError::NotFound(from.to_path_buf()))?;
        self.files
            .lock()
            .expect("fs lock")
            .insert(to.to_path_buf(), data);
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> Result<(), HalError> {
        self.files
            .lock()
            .expect("fs lock")
            .remove(path)
            .map(|_| ())
            .ok_or_else(|| HalError::NotFound(path.to_path_buf()))
    }

    fn metadata_len(&self, path: &Path) -> Result<u64, HalError> {
        self.files
            .lock()
            .expect("fs lock")
            .get(path)
            .map(|data| data.len() as u64)
            .ok_or_else(|| HalError::NotFound(path.to_path_buf()))
    }

    fn exists(&self, path: &Path) -> bool {
        self.files.lock().expect("fs lock").contains_key(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_detection_is_known() {
        let target = Target::current();
        assert_ne!(target.os, Os::Unknown);
        assert_ne!(target.arch, Arch::Unknown);
        assert_ne!(target.triple(), "unknown");
    }

    #[test]
    fn memory_fs_and_clock_are_deterministic() {
        let fs = MemoryFileSystem::default();
        let path = PathBuf::from("/mem/a.txt");
        fs.write(&path, b"hello").unwrap();
        assert_eq!(fs.read(&path).unwrap(), b"hello");
        assert_eq!(fs.metadata_len(&path).unwrap(), 5);
        fs.rename(&path, PathBuf::from("/mem/b.txt").as_path())
            .unwrap();
        assert!(!fs.exists(&path));

        let clock = MemoryClock::new(10);
        clock.sleep(Duration::from_nanos(5));
        assert_eq!(clock.now_ns(), 15);
    }
}
