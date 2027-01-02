use std::collections::VecDeque;
use std::ffi::{c_int, c_uint, c_void};
use std::os::windows::ffi::OsStrExt;

use super::font::scale;
use super::interaction::{Interaction, Key, Modifiers};
use super::{
    try_render_ui_sized, HitMap, MAX_HEIGHT, MAX_WIDTH, MIN_HEIGHT, MIN_WIDTH, WIDE_HEIGHT,
    WIDE_WIDTH,
};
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

const WM_SIZE: Uint = 0x0005;
const WM_KILLFOCUS: Uint = 0x0008;
const WM_DESTROY: Uint = 0x0002;
const WM_CLOSE: Uint = 0x0010;
const WM_KEYDOWN: Uint = 0x0100;
const WM_CHAR: Uint = 0x0102;
const WM_LBUTTONDOWN: Uint = 0x0201;
const WM_LBUTTONUP: Uint = 0x0202;
const WM_MOUSEMOVE: Uint = 0x0200;
const WM_RBUTTONDOWN: Uint = 0x0204;
const WM_MBUTTONDOWN: Uint = 0x0207;
const WM_MBUTTONUP: Uint = 0x0208;
const WM_MOUSEWHEEL: Uint = 0x020a;
const WM_CAPTURECHANGED: Uint = 0x0215;

#[repr(C)]
struct ClientPoint {
    x: i32,
    y: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn ScreenToClient(window: Hwnd, point: *mut ClientPoint) -> c_int;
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
    fn GetKeyState(virtual_key: c_int) -> i16;
    fn GetDpiForWindow(window: Hwnd) -> Uint;
    fn GetDpiForSystem() -> Uint;
    fn SetProcessDpiAwarenessContext(value: isize) -> c_int;
    fn SetWindowPos(
        window: Hwnd,
        insert_after: Hwnd,
        x: c_int,
        y: c_int,
        cx: c_int,
        cy: c_int,
        flags: Uint,
    ) -> c_int;
}

const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;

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
    Key(usize, Modifiers),
    Char(u32),
    PointerDown(i32, i32, Modifiers),
    ContextClick(i32, i32),
    PointerMove(i32, i32),
    PointerUp(i32, i32),
    CancelNodeDrag,
    PanStart(i32, i32),
    PanEnd,
    Wheel(i32, i32, i32),
    Resize(i32, i32),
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
                liucast_log::debug!("ui::win32", "WM_CLOSE -> quit");
                PostQuitMessage(0);
                0
            }
            WM_SIZE => {
                let width = (l_param & 0xffff) as i32;
                let height = ((l_param >> 16) & 0xffff) as i32;
                push_input(RawInput::Resize(width, height));
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            WM_KEYDOWN => {
                push_input(RawInput::Key(
                    w_param,
                    Modifiers {
                        shift: GetKeyState(0x10) < 0,
                        ctrl: GetKeyState(0x11) < 0,
                        alt: GetKeyState(0x12) < 0,
                    },
                ));
                0
            }
            WM_CHAR => {
                push_input(RawInput::Char(w_param as u32));
                0
            }
            WM_LBUTTONDOWN => {
                SetCapture(window);
                let mods = Modifiers {
                    shift: (GetKeyState(0x10) as u16 & 0x8000) != 0,
                    ctrl: (GetKeyState(0x11) as u16 & 0x8000) != 0,
                    alt: (GetKeyState(0x12) as u16 & 0x8000) != 0,
                };
                push_input(RawInput::PointerDown(
                    (l_param & 0xffff) as i16 as i32,
                    ((l_param >> 16) & 0xffff) as i16 as i32,
                    mods,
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
                push_input(RawInput::PointerUp(
                    (l_param & 0xffff) as i16 as i32,
                    ((l_param >> 16) & 0xffff) as i16 as i32,
                ));
                ReleaseCapture();
                0
            }
            WM_KILLFOCUS | WM_CAPTURECHANGED => {
                push_input(RawInput::CancelNodeDrag);
                0
            }
            WM_RBUTTONDOWN => {
                push_input(RawInput::ContextClick(
                    (l_param & 0xffff) as i16 as i32,
                    ((l_param >> 16) & 0xffff) as i16 as i32,
                ));
                0
            }
            WM_MBUTTONDOWN => {
                SetCapture(window);
                push_input(RawInput::PanStart(
                    (l_param & 0xffff) as i16 as i32,
                    ((l_param >> 16) & 0xffff) as i16 as i32,
                ));
                0
            }
            WM_MBUTTONUP => {
                ReleaseCapture();
                push_input(RawInput::PanEnd);
                0
            }
            WM_MOUSEWHEEL => {
                let mut point = ClientPoint {
                    x: (l_param & 0xffff) as i16 as i32,
                    y: ((l_param >> 16) & 0xffff) as i16 as i32,
                };
                if ScreenToClient(window, &mut point) != 0 {
                    push_input(RawInput::Wheel(
                        point.x,
                        point.y,
                        ((w_param >> 16) & 0xffff) as i16 as i32,
                    ));
                }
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
    width: usize,
    height: usize,
    wheel_delta: i32,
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
        let title = wide("LiuCast - estudio local");
        // SAFETY: all strings are NUL-terminated UTF-16 and structures use the
        // documented Win32 ABI on both x86_64 and aarch64.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let dpi = GetDpiForSystem();
            let scale_percent = scale::from_environment().unwrap_or_else(|| scale::from_dpi(dpi));
            scale::set_percent(scale_percent);
            let instance = GetModuleHandleW(std::ptr::null());
            if instance.is_null() {
                liucast_log::warn!("ui::win32", "GetModuleHandleW returned null");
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
                liucast_log::warn!("ui::win32", "RegisterClassW failed");
                return Err(UiError::Unsupported("Win32 class registration failed"));
            }
            let mut backend = Self {
                instance,
                window: std::ptr::null_mut(),
                class_name,
                hitmap: HitMap::default(),
                interaction: Interaction::new(),
                events: VecDeque::new(),
                width: WIDE_WIDTH,
                height: WIDE_HEIGHT,
                wheel_delta: 0,
            };
            backend.window = CreateWindowExW(
                0,
                backend.class_name.as_ptr(),
                title.as_ptr(),
                0x00cf_0000,
                i32::MIN,
                i32::MIN,
                scale::to_physical(WIDE_WIDTH as i32),
                scale::to_physical(WIDE_HEIGHT as i32),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null_mut(),
            );
            if backend.window.is_null() {
                liucast_log::error!("ui::win32", "CreateWindowExW returned null");
                return Err(UiError::Unsupported("Win32 window creation failed"));
            }
            let dpi = GetDpiForWindow(backend.window);
            if dpi > 0 {
                scale::set_percent(
                    scale::from_environment().unwrap_or_else(|| scale::from_dpi(dpi)),
                );
            }
            let (phys_w, phys_h) = scale::physical_size(WIDE_WIDTH, WIDE_HEIGHT);
            backend.width = phys_w.clamp(MIN_WIDTH, MAX_WIDTH);
            backend.height = phys_h.clamp(MIN_HEIGHT, MAX_HEIGHT);
            SetWindowPos(
                backend.window,
                std::ptr::null_mut(),
                0,
                0,
                backend.width as c_int,
                backend.height as c_int,
                0x0002 | 0x0004 | 0x0020,
            );
            ShowWindow(backend.window, 5);
            UpdateWindow(backend.window);
            liucast_log::info!(
                "ui::win32",
                "window created: hwnd={:p} {}x{}",
                backend.window,
                WIDE_WIDTH,
                WIDE_HEIGHT
            );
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
                RawInput::Key(vk, mods) => {
                    let key = if mods.ctrl && (0x41..=0x5a).contains(&vk) {
                        char::from_u32(vk as u32).map(Key::Char)
                    } else {
                        Key::from_win32_vk(vk)
                    };
                    if let Some(key) = key {
                        self.interaction.win32_key_down(key, mods, &mut self.events);
                    }
                }
                RawInput::Char(code) => {
                    if let Some(ch) = char::from_u32(code) {
                        if !ch.is_control() {
                            self.interaction.key(Key::Char(ch), &mut self.events);
                        }
                    }
                }
                RawInput::PointerDown(x, y, mods) => {
                    liucast_log::debug!("ui::win32", "event ButtonDown x={x} y={y}");
                    self.interaction
                        .pointer_down_with(&self.hitmap, x, y, mods, &mut self.events)
                }
                RawInput::ContextClick(x, y) => {
                    self.interaction
                        .context_click(&self.hitmap, x, y, &mut self.events);
                }
                RawInput::PointerMove(x, y) => {
                    liucast_log::trace!("ui::win32", "event Motion x={x} y={y}");
                    self.interaction
                        .pointer_move(&self.hitmap, x, y, &mut self.events)
                }
                RawInput::PointerUp(x, y) => {
                    liucast_log::debug!("ui::win32", "event ButtonUp");
                    self.interaction
                        .pointer_release(&self.hitmap, x, y, &mut self.events);
                }
                RawInput::CancelNodeDrag => {
                    self.interaction.cancel_node_drag(&mut self.events);
                }
                RawInput::PanStart(x, y) => self.interaction.pan_start(&self.hitmap, x, y),
                RawInput::PanEnd => self.interaction.pan_end(),
                RawInput::Wheel(x, y, delta) => {
                    let delta = self.wheel_delta + delta;
                    self.wheel_delta = delta % 120;
                    self.interaction
                        .wheel(&self.hitmap, x, y, delta / 120, &mut self.events);
                }
                RawInput::Resize(width, height) => {
                    if width > 0 && height > 0 {
                        let min_w = scale::to_physical_usize(MIN_WIDTH).max(MIN_WIDTH);
                        let min_h = scale::to_physical_usize(MIN_HEIGHT).max(MIN_HEIGHT);
                        let new_width = (width as usize).clamp(min_w, MAX_WIDTH);
                        let new_height = (height as usize).clamp(min_h, MAX_HEIGHT);
                        if (new_width, new_height) != (self.width, self.height) {
                            self.width = new_width;
                            self.height = new_height;
                            liucast_log::info!(
                                "ui::win32",
                                "window resized to {}x{}",
                                self.width,
                                self.height
                            );
                            self.interaction.request_redraw();
                        }
                    }
                }
            }
        }
        let event = self.events.pop_front();
        if let Some(event) = event.as_ref().filter(|event| {
            !matches!(
                event,
                UiEvent::InspectorChar(_) | UiEvent::InspectorBackspace
            )
        }) {
            liucast_log::debug!("ui::win32", "emitting UiEvent: {event:?}");
        }
        Ok(event)
    }

    pub(super) fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        self.interaction
            .set_design_lut_editing(snapshot.design_lut_editor.is_some());
        self.interaction
            .set_design_oauth_editing(snapshot.design_oauth.configuration.is_some());
        self.interaction
            .set_design_stream_keys_editing(snapshot.design_stream_keys.is_some());
        static PRESENT_LOGGED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        self.interaction.set_design_mode(
            snapshot.design_state.is_some(),
            [self.width as u32, self.height as u32],
        );
        let rendered = try_render_ui_sized(snapshot, self.width, self.height)?;
        if !PRESENT_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            liucast_log::info!(
                "ui::win32",
                "first present: {}x{} {} pixels ({} bytes) src_align64={} widgets={} recording={} status={:?}",
                self.width,
                self.height,
                rendered.pixels.len(),
                rendered.pixels.len() * 4,
                (rendered.pixels.as_ptr() as usize) % 64,
                snapshot.layout.widgets.len(),
                snapshot.recording,
                snapshot.status
            );
        }
        let pixels = rendered.pixels;
        self.hitmap = rendered.hitmap;
        self.interaction.sync(
            snapshot.recording,
            snapshot.streaming,
            snapshot.config.is_some(),
            snapshot
                .config
                .map(|config| config.text_focus)
                .unwrap_or(false),
            snapshot.view_mode,
        );
        self.interaction.sync_flags(
            snapshot.palette_open,
            snapshot.inspector_text_focus,
            snapshot.scene_rename.is_some(),
        );
        let title = format!(
            "LiuCast | {} | MODO {} | RUIDO {} | TRAMA {} | MOCK {}",
            snapshot.status,
            snapshot.view_mode.label_es(),
            if snapshot.chrome.noise_enabled {
                "SI"
            } else {
                "NO"
            },
            if snapshot.chrome.dither_enabled {
                "SI"
            } else {
                "NO"
            },
            if snapshot.mock_enabled { "SI" } else { "NO" },
        );
        let title: Vec<u16> = std::ffi::OsStr::new(&title)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as Dword,
                width: self.width as i32,
                height: -(self.height as i32),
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
                self.width as c_int,
                self.height as c_int,
                0,
                0,
                self.width as c_int,
                self.height as c_int,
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
        liucast_log::debug!("ui::win32", "closing Win32 window={:p}", self.window);
        // SAFETY: the window and class belong to this backend instance.
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            if !self.instance.is_null() {
                UnregisterClassW(self.class_name.as_ptr(), self.instance);
            }
        }
        liucast_log::debug!("ui::win32", "Win32 backend closed");
    }
}
