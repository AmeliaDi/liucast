use super::{HeadlessBackend, UiBackend, UiError, UiEvent, UiSnapshot};

#[cfg(target_os = "windows")]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

pub const NATIVE_WIDTH: usize = 960;
pub const NATIVE_HEIGHT: usize = 540;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeBackendKind {
    X11,
    Win32,
    Headless,
}

enum NativeInner {
    #[cfg(target_os = "linux")]
    X11(x11::X11Backend),
    #[cfg(target_os = "windows")]
    Win32(win32::Win32Backend),
    Headless(HeadlessBackend),
}

pub struct NativeBackend {
    inner: NativeInner,
    fallback_reason: Option<String>,
}

impl NativeBackend {
    pub fn new() -> Result<Self, UiError> {
        #[cfg(target_os = "linux")]
        {
            x11::X11Backend::open().map(|backend| Self {
                inner: NativeInner::X11(backend),
                fallback_reason: None,
            })
        }
        #[cfg(target_os = "windows")]
        {
            win32::Win32Backend::open().map(|backend| Self {
                inner: NativeInner::Win32(backend),
                fallback_reason: None,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            Err(UiError::Unsupported(
                "native windows are implemented for Linux and Windows",
            ))
        }
    }

    pub fn headless() -> Self {
        Self {
            inner: NativeInner::Headless(HeadlessBackend::default()),
            fallback_reason: None,
        }
    }

    pub fn with_fallback() -> Self {
        match Self::new() {
            Ok(backend) => backend,
            Err(error) => Self {
                inner: NativeInner::Headless(HeadlessBackend::default()),
                fallback_reason: Some(error.to_string()),
            },
        }
    }

    pub const fn kind(&self) -> NativeBackendKind {
        match &self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(_) => NativeBackendKind::X11,
            #[cfg(target_os = "windows")]
            NativeInner::Win32(_) => NativeBackendKind::Win32,
            NativeInner::Headless(_) => NativeBackendKind::Headless,
        }
    }

    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }
}

impl UiBackend for NativeBackend {
    fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError> {
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(backend) => backend.poll_event(),
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.poll_event(),
            NativeInner::Headless(backend) => backend.poll_event(),
        }
    }

    fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(backend) => backend.present(snapshot),
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.present(snapshot),
            NativeInner::Headless(backend) => backend.present(snapshot),
        }
    }
}

const DESKTOP: u32 = 0x0000_8080;
const FACE: u32 = 0x00c0_c0c0;
const SOFT: u32 = 0x00df_dfdf;
const LIGHT: u32 = 0x00ff_ffff;
const SHADOW: u32 = 0x0080_8080;
const DARK: u32 = 0x0000_0000;
const NAVY: u32 = 0x0000_0080;
const RED: u32 = 0x00a0_0000;
const GREEN: u32 = 0x0000_6000;

fn fill(pixels: &mut [u32], color: u32) {
    pixels.fill(color);
}

// TODO(opt-hw): the software renderer fills bevels, dither and noise pixel by
// pixel on the CPU. Move the canvas to a scanned-line SIMD/SIMD-register pass
// (x86 SSE2/AVX2, ARM NEON) or a GPU shader via the display backend to keep
// 60 FPS renders free for the capture thread.

#[allow(clippy::too_many_arguments)]
fn rectangle(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = (x + w).clamp(0, width as i32) as usize;
    let y1 = (y + h).clamp(0, height as i32) as usize;
    for row in y0..y1 {
        pixels[row * width + x0..row * width + x1].fill(color);
    }
}

#[allow(clippy::too_many_arguments)]
fn bevel(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    rectangle(pixels, width, height, x, y, w, h, color);
    rectangle(pixels, width, height, x, y, w, 1, LIGHT);
    rectangle(pixels, width, height, x, y, 1, h, LIGHT);
    rectangle(pixels, width, height, x, y + h - 1, w, 1, DARK);
    rectangle(pixels, width, height, x + w - 1, y, 1, h, DARK);
    rectangle(pixels, width, height, x + 1, y + h - 2, w - 2, 1, SHADOW);
    rectangle(pixels, width, height, x + w - 2, y + 1, 1, h - 2, SHADOW);
}

#[allow(clippy::too_many_arguments)]
fn outline(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    rectangle(pixels, width, height, x, y, w, 1, color);
    rectangle(pixels, width, height, x, y + h - 1, w, 1, color);
    rectangle(pixels, width, height, x, y, 1, h, color);
    rectangle(pixels, width, height, x + w - 1, y, 1, h, color);
}

pub(crate) fn render_snapshot(snapshot: &UiSnapshot) -> Vec<u32> {
    let width = NATIVE_WIDTH;
    let height = NATIVE_HEIGHT;
    let mut pixels = vec![0_u32; width * height];
    fill(&mut pixels, DESKTOP);
    bevel(&mut pixels, width, height, 8, 8, 944, 524, FACE);
    rectangle(&mut pixels, width, height, 12, 12, 936, 28, NAVY);
    bevel(&mut pixels, width, height, 12, 44, 936, 40, FACE);
    bevel(
        &mut pixels,
        width,
        height,
        20,
        52,
        64,
        24,
        if snapshot.recording { RED } else { FACE },
    );
    for index in 0..5 {
        bevel(
            &mut pixels,
            width,
            height,
            100 + index * 72,
            54,
            64,
            20,
            if snapshot
                .modules
                .get(index as usize)
                .is_some_and(|module| module.state == liucast_ui_core::UiModuleState::Live)
            {
                SOFT
            } else {
                SHADOW
            },
        );
    }
    bevel(&mut pixels, width, height, 16, 92, 148, 336, FACE);
    bevel(&mut pixels, width, height, 796, 92, 148, 336, FACE);
    for index in 0..6 {
        bevel(
            &mut pixels,
            width,
            height,
            24,
            108 + index * 44,
            132,
            32,
            SOFT,
        );
    }
    bevel(&mut pixels, width, height, 172, 92, 616, 336, DARK);
    let available_width = 608_i32;
    let available_height = 320_i32;
    let (canvas_width, canvas_height) = if snapshot.active_canvas == 2 {
        let mut h = available_height;
        let mut w = h * 9 / 16;
        if w > available_width {
            w = available_width;
            h = w * 16 / 9;
        }
        (w, h)
    } else {
        let mut w = available_width;
        let mut h = w * 9 / 16;
        if h > available_height {
            h = available_height;
            w = h * 16 / 9;
        }
        (w, h)
    };
    let canvas_x = 176 + (available_width - canvas_width) / 2;
    let canvas_y = 100 + (available_height - canvas_height) / 2;
    outline(
        &mut pixels,
        width,
        height,
        canvas_x + canvas_width / 20,
        canvas_y + canvas_height / 20,
        canvas_width * 9 / 10,
        canvas_height * 9 / 10,
        SHADOW,
    );
    bevel(
        &mut pixels,
        width,
        height,
        canvas_x + canvas_width / 10,
        canvas_y + canvas_height / 10,
        canvas_width * 2 / 5,
        canvas_height * 3 / 10,
        FACE,
    );
    bevel(
        &mut pixels,
        width,
        height,
        canvas_x + canvas_width * 11 / 20,
        canvas_y + canvas_height * 3 / 20,
        canvas_width * 7 / 20,
        canvas_height / 4,
        SOFT,
    );
    bevel(&mut pixels, width, height, 16, 436, 928, 72, FACE);
    rectangle(
        &mut pixels,
        width,
        height,
        24,
        444,
        8,
        56,
        if snapshot.recording { RED } else { GREEN },
    );
    for (x, y) in (16..944)
        .step_by(4)
        .flat_map(|x| (44..508).step_by(4).map(move |y| (x, y)))
    {
        let offset = y * width + x;
        if pixels[offset] == FACE && snapshot.chrome.dither_at(x as u32, y as u32) {
            pixels[offset] = SOFT;
        } else if pixels[offset] == FACE && snapshot.chrome.noise_at(x as u32, y as u32) {
            pixels[offset] = 0x00bc_bcbc;
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_ui_core::UiCore;

    #[test]
    fn explicit_headless_fallback_can_present_without_a_display() {
        let core = UiCore::default();
        let snapshot = UiSnapshot::from_core(&core);
        let mut backend = NativeBackend::headless();
        backend.present(&snapshot).unwrap();
        assert_eq!(backend.kind(), NativeBackendKind::Headless);
        assert!(backend.fallback_reason().is_none());
        assert_eq!(
            render_snapshot(&snapshot).len(),
            NATIVE_WIDTH * NATIVE_HEIGHT
        );
    }
}
