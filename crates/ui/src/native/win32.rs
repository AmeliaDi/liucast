use std::collections::VecDeque;
use std::ffi::{c_int, c_uint, c_void};
use std::os::windows::ffi::OsStrExt;

use super::interaction::{Interaction, Key};
use super::{render_ui, HitMap, NATIVE_HEIGHT, NATIVE_WIDTH};
use crate::{UiError, UiEvent, UiSnapshot};

type Hwnd = *mut c_void;
type Hinstance = *mut c_void;
type Hdc = *mut c_void;
type Word = u16;
type Dword = u32;
type Uint = c_uint;
type Wparam = usize;
type Lparam = isize;
type Lresult = isize;

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: Uint,
    w_param: Wparam,
    l_param: Lparam,
    time: Dword,
    point: Point,
    private: Dword,
}

#[repr(C)]
struct WndClassW {
    style: Uint,
    window_proc: Option<unsafe extern "system" fn(Hwnd, Uint, Wparam, Lparam) -> Lresult>,
    class_extra: c_int,
    window_extra: c_int,
    instance: Hinstance,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
}

#[repr(C)]
struct BitmapInfoHeader {
    size: Dword,
    width: i32,
    height: i32,
    planes: Word,
    bit_count: Word,
    compression: Dword,
    size_image: Dword,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    colors_used: Dword,
    colors_important: Dword,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [Dword; 1],
}

const WM_DESTROY: Uint = 0x0002;
const WM_CLOSE: Uint = 0x0010;
const WM_KEYDOWN: Uint = 0x0100;
const WM_LBUTTONDOWN: Uint = 0x0201;
const WM_LBUTTONUP: Uint = 0x0202;
const WM_MOUSEMOVE: Uint = 0x0200;

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WndClassW) -> Word;
    fn UnregisterClassW(class_name: *const u16, instance: Hinstance) -> c_int;
    #[allow(clippy::too_many_arguments)]
    fn CreateWindowExW(
        extended_style: Dword,
        class_name: *const u16,
        window_name: *const u16,
        style: Dword,
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
        parent: Hwnd,
        menu: *mut c_void,
        instance: Hinstance,
        parameter: *mut c_void,
    ) -> Hwnd;
    fn DestroyWindow(window: Hwnd) -> c_int;
    fn ShowWindow(window: Hwnd, command: c_int) -> c_int;
    fn UpdateWindow(window: Hwnd) -> c_int;
    fn PeekMessageW(
        message: *mut Msg,
        window: Hwnd,
        minimum: Uint,
        maximum: Uint,
        remove: Uint,
    ) -> c_int;
    fn TranslateMessage(message: *const Msg) -> c_int;
    fn DispatchMessageW(message: *const Msg) -> Lresult;
    fn DefWindowProcW(window: Hwnd, message: Uint, w_param: Wparam, l_param: Lparam) -> Lresult;
    fn PostQuitMessage(exit_code: c_int);
    fn GetDC(window: Hwnd) -> Hdc;
    fn ReleaseDC(window: Hwnd, dc: Hdc) -> c_int;
    fn SetWindowTextW(window: Hwnd, text: *const u16) -> c_int;
    fn SetCapture(window: Hwnd) -> Hwnd;
    fn ReleaseCapture() -> c_int;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    #[allow(clippy::too_many_arguments)]
    fn StretchDIBits(
        dc: Hdc,
        x_destination: c_int,
        y_destination: c_int,
        destination_width: c_int,
        destination_height: c_int,
        x_source: c_int,
        y_source: c_int,
        source_width: c_int,
        source_height: c_int,
        bits: *const c_void,
        info: *const BitmapInfo,
        usage: Uint,
        raster_operation: Dword,
    ) -> c_int;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> Hinstance;
}

// Pointer events are queued by `window_proc` and drained by `poll_event`,
// since the window procedure cannot borrow the backend state.
static mut INPUT_QUEUE: VecDeque<RawInput> = VecDeque::new();

enum RawInput {
    Key(usize),
    PointerDown(i32, i32),
    PointerMove(i32, i32),
    PointerUp,
}

fn push_input(input: RawInput) {
    // SAFETY: the UI loop is single threaded on Windows (PeekMessage and the
    // user32 dispatcher run on the creating thread) so this static queue is
    // only touched from that thread.
    unsafe {
        let queue = &mut *std::ptr::addr_of_mut!(INPUT_QUEUE);
        if queue.len() >= 128 {
            queue.pop_front();
        }
        queue.push_back(input);
    }
}

fn pop_input() -> Option<RawInput> {
    // SAFETY: see `push_input`.
    unsafe {
        let queue = &mut *std::ptr::addr_of_mut!(INPUT_QUEUE);
        queue.pop_front()
    }
}

unsafe extern "system" fn window_proc(
    window: Hwnd,
    message: Uint,
    w_param: Wparam,
    l_param: Lparam,
) -> Lresult {
    unsafe {
        match message {
            WM_CLOSE => {
                PostQuitMessage(0);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            WM_KEYDOWN => {
                push_input(RawInput::Key(w_param));
                0
            }
            WM_LBUTTONDOWN => {
                SetCapture(window);
                push_input(RawInput::PointerDown(
                    (l_param & 0xffff) as i16 as i32,
                    ((l_param >> 16) & 0xffff) as i16 as i32,
                ));
                0
            }
            WM_MOUSEMOVE => {
                push_input(RawInput::PointerMove(
                    (l_param & 0xffff) as i16 as i32,
                    ((l_param >> 16) & 0xffff) as i16 as i32,
                ));
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                push_input(RawInput::PointerUp);
                0
            }
            _ => DefWindowProcW(window, message, w_param, l_param),
        }
    }
}

pub(super) struct Win32Backend {
    instance: Hinstance,
    window: Hwnd,
    class_name: Vec<u16>,
    hitmap: HitMap,
    interaction: Interaction,
    events: VecDeque<UiEvent>,
}

impl Win32Backend {
    pub(super) fn open() -> Result<Self, UiError> {
        let wide = |text: &str| {
            std::ffi::OsStr::new(text)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect::<Vec<u16>>()
        };
        let class_name = wide("LiuCast.Native.1985");
        let title = wide("LiuCast - local studio");
        // SAFETY: all strings are NUL-terminated UTF-16 and structures use the
        // documented Win32 ABI on both x86_64 and aarch64.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            if instance.is_null() {
                return Err(UiError::Unsupported("Win32 module handle is unavailable"));
            }
            let class = WndClassW {
                style: 0,
                window_proc: Some(window_proc),
                class_extra: 0,
                window_extra: 0,
                instance,
                icon: std::ptr::null_mut(),
                cursor: std::ptr::null_mut(),
                background: std::ptr::null_mut(),
                menu_name: std::ptr::null(),
                class_name: class_name.as_ptr(),
            };
            if RegisterClassW(&class) == 0 {
                return Err(UiError::Unsupported("Win32 class registration failed"));
            }
            let mut backend = Self {
                instance,
                window: std::ptr::null_mut(),
                class_name,
                hitmap: HitMap::default(),
                interaction: Interaction::new(),
                events: VecDeque::new(),
            };
            backend.window = CreateWindowExW(
                0,
                backend.class_name.as_ptr(),
                title.as_ptr(),
                0x00cf_0000,
                i32::MIN,
                i32::MIN,
                NATIVE_WIDTH as c_int,
                NATIVE_HEIGHT as c_int,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null_mut(),
            );
            if backend.window.is_null() {
                return Err(UiError::Unsupported("Win32 window creation failed"));
            }
            ShowWindow(backend.window, 5);
            UpdateWindow(backend.window);
            Ok(backend)
        }
    }

    pub(super) fn take_redraw(&mut self) -> bool {
        self.interaction.take_redraw()
    }

    pub(super) fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError> {
        // SAFETY: MSG is a plain C input/output structure; zero is a valid
        // initialization before PeekMessageW fills it.
        unsafe {
            let mut message: Msg = std::mem::zeroed();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) != 0 {
                if message.message == 0x0012 {
                    self.events.push_back(UiEvent::Quit);
                    continue;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        while let Some(input) = pop_input() {
            match input {
                RawInput::Key(vk) => {
                    if let Some(key) = Key::from_win32_vk(vk) {
                        self.interaction.key(key, &mut self.events);
                    }
                }
                RawInput::PointerDown(x, y) => {
                    self.interaction
                        .pointer_down(&self.hitmap, x, y, &mut self.events)
                }
                RawInput::PointerMove(x, y) => {
                    self.interaction
                        .pointer_move(&self.hitmap, x, y, &mut self.events)
                }
                RawInput::PointerUp => self.interaction.pointer_up(&mut self.events),
            }
        }
        Ok(self.events.pop_front())
    }

    pub(super) fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        let rendered = render_ui(snapshot);
        let pixels = rendered.pixels;
        self.hitmap = rendered.hitmap;
        self.interaction.sync(snapshot.recording);
        let title = format!(
            "LiuCast | {} | NOISE {} | DITHER {} | MOCK {}",
            snapshot.status,
            if snapshot.chrome.noise_enabled {
                "ON"
            } else {
                "OFF"
            },
            if snapshot.chrome.dither_enabled {
                "ON"
            } else {
                "OFF"
            },
            if snapshot.mock_enabled { "ON" } else { "OFF" },
        );
        let title: Vec<u16> = std::ffi::OsStr::new(&title)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as Dword,
                width: NATIVE_WIDTH as i32,
                height: -(NATIVE_HEIGHT as i32),
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: (pixels.len() * 4) as Dword,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                colors_used: 0,
                colors_important: 0,
            },
            colors: [0],
        };
        // SAFETY: the framebuffer and BITMAPINFO outlive StretchDIBits; the DC
        // is always released before returning.
        unsafe {
            SetWindowTextW(self.window, title.as_ptr());
            let dc = GetDC(self.window);
            if dc.is_null() {
                return Err(UiError::Unsupported("Win32 device context is unavailable"));
            }
            StretchDIBits(
                dc,
                0,
                0,
                NATIVE_WIDTH as c_int,
                NATIVE_HEIGHT as c_int,
                0,
                0,
                NATIVE_WIDTH as c_int,
                NATIVE_HEIGHT as c_int,
                pixels.as_ptr().cast(),
                &info,
                0,
                0x00cc_0020,
            );
            ReleaseDC(self.window, dc);
        }
        self.interaction.take_redraw();
        Ok(())
    }
}

impl Drop for Win32Backend {
    fn drop(&mut self) {
        // SAFETY: the window and class belong to this backend instance.
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            if !self.instance.is_null() {
                UnregisterClassW(self.class_name.as_ptr(), self.instance);
            }
        }
    }
}
