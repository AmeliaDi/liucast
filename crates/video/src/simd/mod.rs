//! Runtime-selected SIMD kernels with a portable fallback that is always
//! compiled.
//!
//! Every kernel here is bit-identical to its portable reference in
//! [`crate::blend`], [`crate::color`] and [`crate::dither`] because all of them
//! use the same integer formulas and the same rounding offsets. The dispatch
//! writes the selected backend once to the diagnostic log (`video::simd`).

#[cfg(target_arch = "aarch64")]
pub mod neon;
#[cfg(target_arch = "x86_64")]
pub mod x86;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Pixel kernels selected at runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PixelBackend {
    Portable,
    Sse41,
    Avx2,
    Neon,
}

impl PixelBackend {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Portable => "portable",
            Self::Sse41 => "sse4.1",
            Self::Avx2 => "avx2",
            Self::Neon => "neon",
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::Portable => 0,
            Self::Sse41 => 1,
            Self::Avx2 => 2,
            Self::Neon => 3,
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Sse41,
            2 => Self::Avx2,
            3 => Self::Neon,
            _ => Self::Portable,
        }
    }
}

static BACKEND: AtomicU8 = AtomicU8::new(0);
static DETECTED: AtomicBool = AtomicBool::new(false);

fn detect() -> PixelBackend {
    #[cfg(target_arch = "x86_64")]
    {
        // SSSE3 is required by the byte-shuffle helpers used by every x86
        // kernel, so the AVX2 tier also gates on it (AVX2 does not imply
        // SSSE3 architecturally) and the SSE4.1 tier does too.
        let ssse3 = std::arch::is_x86_feature_detected!("ssse3");
        if std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("sse4.1")
            && ssse3
        {
            return PixelBackend::Avx2;
        }
        if std::arch::is_x86_feature_detected!("sse4.1") && ssse3 {
            return PixelBackend::Sse41;
        }
        PixelBackend::Portable
    }
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("neon") {
            return PixelBackend::Neon;
        }
        PixelBackend::Portable
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        PixelBackend::Portable
    }
}

/// Returns the pixel backend for this process, detecting it on first use and
/// logging the choice exactly once.
pub fn pixel_backend() -> PixelBackend {
    if DETECTED.load(Ordering::Acquire) {
        return PixelBackend::from_code(BACKEND.load(Ordering::Relaxed));
    }
    let selected = detect();
    BACKEND.store(selected.code(), Ordering::Relaxed);
    DETECTED.store(true, Ordering::Release);
    liucast_log::info!(
        "video::simd",
        "pixel backend selected: {} (arch={})",
        selected.name(),
        std::env::consts::ARCH
    );
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_is_stable_and_named() {
        let first = pixel_backend();
        let second = pixel_backend();
        assert_eq!(first, second);
        assert!(matches!(
            first.name(),
            "portable" | "sse4.1" | "avx2" | "neon"
        ));
        #[cfg(target_arch = "x86_64")]
        assert!(matches!(
            first,
            PixelBackend::Portable | PixelBackend::Sse41 | PixelBackend::Avx2
        ));
        #[cfg(target_arch = "aarch64")]
        assert!(matches!(first, PixelBackend::Portable | PixelBackend::Neon));
    }

    #[test]
    fn backend_codes_round_trip() {
        for backend in [
            PixelBackend::Portable,
            PixelBackend::Sse41,
            PixelBackend::Avx2,
            PixelBackend::Neon,
        ] {
            assert_eq!(PixelBackend::from_code(backend.code()), backend);
        }
    }
}
