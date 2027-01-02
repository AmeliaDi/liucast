use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};

use super::font::scale;
use super::interaction::{Interaction, Key, Modifiers};
use super::{
    try_render_ui_sized, HitMap, MAX_HEIGHT, MAX_WIDTH, MIN_HEIGHT, MIN_WIDTH, WIDE_HEIGHT,
    WIDE_WIDTH,
};
use crate::{UiError, UiEvent, UiSnapshot};

#[cfg_attr(not(target_env = "musl"), link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

struct Library(*mut c_void);

impl Library {
    fn open() -> Result<Self, UiError> {
        let name = c"libX11.so.6";
        // SAFETY: the name is NUL-terminated and the handle is owned by Library.
        let handle = unsafe { dlopen(name.as_ptr(), 1) };
        if handle.is_null() {
            liucast_log::warn!("ui::x11", "dlopen libX11.so.6 failed");
            Err(UiError::Unsupported("libX11.so.6 is unavailable"))
        } else {
            liucast_log::debug!("ui::x11", "dlopen libX11.so.6 ok");
            Ok(Self(handle))
        }
    }

    fn symbol<T: Copy>(&self, name: &std::ffi::CStr) -> Result<T, UiError> {
        // SAFETY: dlsym returns a symbol from this live library; each caller
        // requests the exact C function-pointer type declared by X11.
        let pointer = unsafe { dlsym(self.0, name.as_ptr()) };
        if pointer.is_null() {
            liucast_log::warn!("ui::x11", "X11 symbol missing: {}", name.to_string_lossy());
            return Err(UiError::Unsupported("libX11 is missing required symbols"));
        }
        debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        // SAFETY: T is a function pointer with pointer size at the call site.
        Ok(unsafe { std::mem::transmute_copy(&pointer) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this handle came from a successful dlopen and is dropped once.
        unsafe {
            let _ = dlclose(self.0);
        }
        liucast_log::debug!("ui::x11", "dlclose libX11.so.6");
    }
}

type Display = c_void;
type Window = c_ulong;
type Atom = c_ulong;
type Gc = *mut c_void;
type KeySym = c_ulong;

#[repr(C)]
struct SizeHints {
    flags: c_long,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    min_width: c_int,
    min_height: c_int,
    max_width: c_int,
    max_height: c_int,
    width_inc: c_int,
    height_inc: c_int,
    min_aspect_x: c_int,
    min_aspect_y: c_int,
    max_aspect_x: c_int,
    max_aspect_y: c_int,
    base_width: c_int,
    base_height: c_int,
    win_gravity: c_int,
}

#[allow(dead_code)]
struct Api {
    library: Library,
    default_screen: unsafe extern "C" fn(*mut Display) -> c_int,
    root_window: unsafe extern "C" fn(*mut Display, c_int) -> Window,
    create_window: unsafe extern "C" fn(
        *mut Display,
        Window,
        c_int,
        c_int,
        c_uint,
        c_uint,
        c_uint,
        c_ulong,
        c_ulong,
    ) -> Window,
    select_input: unsafe extern "C" fn(*mut Display, Window, c_long) -> c_int,
    map_window: unsafe extern "C" fn(*mut Display, Window) -> c_int,
    store_name: unsafe extern "C" fn(*mut Display, Window, *const c_char) -> c_int,
    intern_atom: unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom,
    set_wm_protocols: unsafe extern "C" fn(*mut Display, Window, *mut Atom, c_int) -> c_int,
    set_wm_normal_hints: unsafe extern "C" fn(*mut Display, Window, *mut SizeHints) -> c_int,
    lookup_string:
        unsafe extern "C" fn(*mut XEvent, *mut c_char, c_int, *mut KeySym, *mut c_void) -> c_int,
    pending: unsafe extern "C" fn(*mut Display) -> c_int,
    next_event: unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int,
    flush: unsafe extern "C" fn(*mut Display) -> c_int,
    default_visual: unsafe extern "C" fn(*mut Display, c_int) -> *mut c_void,
    default_depth: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    create_gc: unsafe extern "C" fn(*mut Display, Window, c_ulong, *mut c_void) -> Gc,
    free_gc: unsafe extern "C" fn(*mut Display, Gc) -> c_int,
    #[allow(clippy::type_complexity)]
    create_image: unsafe extern "C" fn(
        *mut Display,
        *mut c_void,
        c_uint,
        c_int,
        c_int,
        *mut c_char,
        c_uint,
        c_uint,
        c_int,
        c_int,
    ) -> *mut c_void,
    put_image: unsafe extern "C" fn(
        *mut Display,
        Window,
        Gc,
        *mut c_void,
        c_int,
        c_int,
        c_int,
        c_int,
        c_uint,
        c_uint,
    ) -> c_int,
    destroy_image: unsafe extern "C" fn(*mut c_void) -> c_int,
    destroy_window: unsafe extern "C" fn(*mut Display, Window) -> c_int,
    close_display: unsafe extern "C" fn(*mut Display) -> c_int,
    resource_manager_string: unsafe extern "C" fn(*mut Display) -> *mut c_char,
}

impl Api {
    fn load() -> Result<Self, UiError> {
        let library = Library::open()?;
        Ok(Self {
            default_screen: library.symbol(c"XDefaultScreen")?,
            root_window: library.symbol(c"XRootWindow")?,
            create_window: library.symbol(c"XCreateSimpleWindow")?,
            select_input: library.symbol(c"XSelectInput")?,
            map_window: library.symbol(c"XMapWindow")?,
            store_name: library.symbol(c"XStoreName")?,
            intern_atom: library.symbol(c"XInternAtom")?,
            set_wm_protocols: library.symbol(c"XSetWMProtocols")?,
            set_wm_normal_hints: library.symbol(c"XSetWMNormalHints")?,
            lookup_string: library.symbol(c"XLookupString")?,
            pending: library.symbol(c"XPending")?,
            next_event: library.symbol(c"XNextEvent")?,
            flush: library.symbol(c"XFlush")?,
            default_visual: library.symbol(c"XDefaultVisual")?,
            default_depth: library.symbol(c"XDefaultDepth")?,
            create_gc: library.symbol(c"XCreateGC")?,
            free_gc: library.symbol(c"XFreeGC")?,
            create_image: library.symbol(c"XCreateImage")?,
            put_image: library.symbol(c"XPutImage")?,
            destroy_image: library.symbol(c"XDestroyImage")?,
            destroy_window: library.symbol(c"XDestroyWindow")?,
            close_display: library.symbol(c"XCloseDisplay")?,
            resource_manager_string: library.symbol(c"XResourceManagerString")?,
            library,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
union ClientData {
    bytes: [c_char; 20],
    shorts: [i16; 10],
    longs: [c_long; 5],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ClientMessage {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    message_type: Atom,
    format: c_int,
    data: ClientData,
}

/// Shared prefix of `XKeyEvent`, `XButtonEvent` and `XMotionEvent`: Xlib puts
/// the pointer coordinates at the same offset in all three.
#[repr(C)]
#[derive(Clone, Copy)]
struct InputEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    detail: c_uint,
}

/// Shared prefix of `XConfigureEvent` (kind/serial/display/event/window).
#[repr(C)]
#[derive(Clone, Copy)]
struct ConfigureEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    event: Window,
    window: Window,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    above: Window,
    override_redirect: c_int,
}

#[repr(C)]
union XEvent {
    kind: c_int,
    client: ClientMessage,
    input: InputEvent,
    configure: ConfigureEvent,
    padding: [c_long; 24],
}

const KEY_PRESS: c_int = 2;
const BUTTON_PRESS: c_int = 4;
const BUTTON_RELEASE: c_int = 5;
const MOTION_NOTIFY: c_int = 6;
const FOCUS_OUT: c_int = 10;
const EXPOSE: c_int = 12;
const CONFIGURE_NOTIFY: c_int = 22;
const CLIENT_MESSAGE: c_int = 33;

const KEY_PRESS_MASK: c_long = 1 << 0;
const BUTTON_PRESS_MASK: c_long = 1 << 2;
const BUTTON_RELEASE_MASK: c_long = 1 << 3;
const POINTER_MOTION_MASK: c_long = 1 << 6;
const EXPOSURE_MASK: c_long = 1 << 15;
const STRUCTURE_NOTIFY_MASK: c_long = 1 << 17;
const FOCUS_CHANGE_MASK: c_long = 1 << 21;

pub(super) struct X11Backend {
    api: Api,
    display: *mut Display,
    window: Window,
    gc: Gc,
    image: *mut c_void,
    pixels: *mut u32,
    wm_delete: Atom,
    hitmap: HitMap,
    interaction: Interaction,
    events: VecDeque<UiEvent>,
    last_title: String,
    width: usize,
    height: usize,
}

impl X11Backend {
    pub(super) fn open() -> Result<Self, UiError> {
        let api = Api::load()?;
        // SAFETY: XOpenDisplay is loaded separately to keep Api initialization
        // infallible after the display has been opened.
        let open_display: unsafe extern "C" fn(*const c_char) -> *mut Display =
            api.library.symbol(c"XOpenDisplay")?;
        let display = unsafe { open_display(std::ptr::null()) };
        if display.is_null() {
            liucast_log::warn!(
                "ui::x11",
                "XOpenDisplay returned null (DISPLAY unavailable)"
            );
            return Err(UiError::Unsupported("no X11 DISPLAY is available"));
        }
        liucast_log::debug!("ui::x11", "XOpenDisplay ok");
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            liucast_log::warn!(
                "ui::x11",
                "Wayland session detected; XWayland can blur scaled buffers. Native Wayland is preferred once the coordinator wires it."
            );
        }
        let scale_percent = query_scale(&api, display);
        scale::set_percent(scale_percent);
        let (phys_w, phys_h) = scale::physical_size(WIDE_WIDTH, WIDE_HEIGHT);
        let phys_w = phys_w.clamp(MIN_WIDTH, MAX_WIDTH);
        let phys_h = phys_h.clamp(MIN_HEIGHT, MAX_HEIGHT);
        let mut backend = Self {
            api,
            display,
            window: 0,
            gc: std::ptr::null_mut(),
            image: std::ptr::null_mut(),
            pixels: std::ptr::null_mut(),
            wm_delete: 0,
            hitmap: HitMap::default(),
            interaction: Interaction::new(),
            events: VecDeque::new(),
            last_title: String::new(),
            width: phys_w,
            height: phys_h,
        };
        // SAFETY: all calls use the opened display and valid dimensions.
        unsafe {
            let screen = (backend.api.default_screen)(display);
            let root = (backend.api.root_window)(display, screen);
            backend.window = (backend.api.create_window)(
                display,
                root,
                0,
                0,
                phys_w as c_uint,
                phys_h as c_uint,
                0,
                0,
                0x0000_8080,
            );
            if backend.window == 0 {
                liucast_log::error!("ui::x11", "XCreateSimpleWindow returned 0");
                return Err(UiError::Unsupported("X11 window creation failed"));
            }
            (backend.api.select_input)(
                display,
                backend.window,
                KEY_PRESS_MASK
                    | BUTTON_PRESS_MASK
                    | BUTTON_RELEASE_MASK
                    | POINTER_MOTION_MASK
                    | EXPOSURE_MASK
                    | STRUCTURE_NOTIFY_MASK
                    | FOCUS_CHANGE_MASK,
            );
            liucast_log::info!(
                "ui::x11",
                "window created: display={:p} screen={screen} root=0x{root:x} window=0x{:x} {}x{}",
                display,
                backend.window,
                phys_w,
                phys_h
            );
            // The adaptive layout accepts any size between MIN and MAX; the
            // software framebuffer is reallocated on ConfigureNotify.
            let mut hints = SizeHints {
                flags: 1 << 4, // PMinSize
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                min_width: scale::to_physical(MIN_WIDTH as i32),
                min_height: scale::to_physical(MIN_HEIGHT as i32),
                max_width: 0,
                max_height: 0,
                width_inc: 0,
                height_inc: 0,
                min_aspect_x: 0,
                min_aspect_y: 0,
                max_aspect_x: 0,
                max_aspect_y: 0,
                base_width: 0,
                base_height: 0,
                win_gravity: 0,
            };
            (backend.api.set_wm_normal_hints)(display, backend.window, &mut hints);
            let title = c"LiuCast - estudio local";
            (backend.api.store_name)(display, backend.window, title.as_ptr());
            backend.wm_delete = (backend.api.intern_atom)(display, c"WM_DELETE_WINDOW".as_ptr(), 0);
            if backend.wm_delete == 0 {
                liucast_log::warn!("ui::x11", "WM_DELETE_WINDOW atom unavailable");
                return Err(UiError::Unsupported("X11 WM_DELETE_WINDOW is unavailable"));
            }
            (backend.api.set_wm_protocols)(display, backend.window, &mut backend.wm_delete, 1);
            backend.gc = (backend.api.create_gc)(display, backend.window, 0, std::ptr::null_mut());
            if backend.gc.is_null() {
                liucast_log::error!("ui::x11", "XCreateGC returned null");
                return Err(UiError::Unsupported("X11 graphics context creation failed"));
            }
            let bytes = phys_w * phys_h * std::mem::size_of::<u32>();
            let data = malloc(bytes).cast::<u32>();
            if data.is_null() {
                liucast_log::error!("ui::x11", "framebuffer malloc({bytes}) failed");
                return Err(UiError::Unsupported("X11 framebuffer allocation failed"));
            }
            let image = (backend.api.create_image)(
                display,
                (backend.api.default_visual)(display, screen),
                (backend.api.default_depth)(display, screen) as c_uint,
                2,
                0,
                data.cast(),
                phys_w as c_uint,
                phys_h as c_uint,
                32,
                0,
            );
            if image.is_null() {
                liucast_log::error!("ui::x11", "XCreateImage returned null");
                free(data.cast());
                return Err(UiError::Unsupported("X11 image creation failed"));
            }
            backend.pixels = data;
            backend.image = image;
            liucast_log::debug!(
                "ui::x11",
                "framebuffer allocated: {bytes} bytes pixels={:p} align64={} image={:p}",
                data,
                (data as usize) % 64,
                image
            );
            (backend.api.map_window)(display, backend.window);
            (backend.api.flush)(display);
            liucast_log::info!("ui::x11", "window mapped");
        }
        Ok(backend)
    }

    pub(super) fn take_redraw(&mut self) -> bool {
        self.interaction.take_redraw()
    }

    pub(super) fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError> {
        // SAFETY: XEvent has the 24-long Xlib ABI size on x86_64/aarch64.
        unsafe {
            while (self.api.pending)(self.display) > 0 {
                let mut event = XEvent { padding: [0; 24] };
                (self.api.next_event)(self.display, (&mut event as *mut XEvent).cast());
                match event.kind {
                    KEY_PRESS => {
                        // SAFETY: event is a KeyPress with the standard XKeyEvent layout.
                        let mut keysym = 0;
                        let mut text = [0 as c_char; 32];
                        // XLookupString honors Shift/Lock; index-zero lookup corrupts typed keys.
                        (self.api.lookup_string)(
                            &mut event,
                            text.as_mut_ptr(),
                            text.len() as c_int,
                            &mut keysym,
                            std::ptr::null_mut(),
                        );
                        if let Some(key) = Key::from_x11_keysym(keysym) {
                            let state = event.input.state;
                            self.interaction.key_with(
                                key,
                                Modifiers {
                                    shift: state & 1 != 0,
                                    ctrl: state & 4 != 0,
                                    alt: state & 8 != 0,
                                },
                                &mut self.events,
                            );
                        } else {
                            liucast_log::trace!(
                                "ui::x11",
                                "event KeyPress ignored keysym=0x{keysym:x}"
                            );
                        }
                    }
                    BUTTON_PRESS => {
                        let input = event.input;
                        liucast_log::debug!(
                            "ui::x11",
                            "event ButtonPress x={} y={} button={}",
                            input.x,
                            input.y,
                            input.detail
                        );
                        let mods = Modifiers {
                            shift: input.state & 0x1 != 0,
                            ctrl: input.state & 0x4 != 0,
                            alt: input.state & 0x8 != 0,
                        };
                        match input.detail {
                            1 => self.interaction.pointer_down_with(
                                &self.hitmap,
                                input.x,
                                input.y,
                                mods,
                                &mut self.events,
                            ),
                            3 => self.interaction.context_click(
                                &self.hitmap,
                                input.x,
                                input.y,
                                &mut self.events,
                            ),
                            2 => self.interaction.pan_start(&self.hitmap, input.x, input.y),
                            4 | 5 => self.interaction.wheel(
                                &self.hitmap,
                                input.x,
                                input.y,
                                if input.detail == 4 { 1 } else { -1 },
                                &mut self.events,
                            ),
                            _ => {}
                        }
                    }
                    BUTTON_RELEASE => {
                        liucast_log::debug!("ui::x11", "event ButtonRelease");
                        let input = event.input;
                        match input.detail {
                            1 => self.interaction.pointer_release(
                                &self.hitmap,
                                input.x,
                                input.y,
                                &mut self.events,
                            ),
                            2 => self.interaction.pan_end(),
                            _ => {}
                        }
                    }
                    FOCUS_OUT => {
                        self.interaction.cancel_node_drag(&mut self.events);
                    }
                    MOTION_NOTIFY => {
                        let input = event.input;
                        liucast_log::trace!(
                            "ui::x11",
                            "event MotionNotify x={} y={}",
                            input.x,
                            input.y
                        );
                        self.interaction.pointer_move(
                            &self.hitmap,
                            input.x,
                            input.y,
                            &mut self.events,
                        );
                    }
                    EXPOSE => {
                        liucast_log::trace!("ui::x11", "event Expose -> redraw");
                        self.interaction.request_redraw();
                    }
                    CONFIGURE_NOTIFY => {
                        let configure = event.configure;
                        self.resize(configure.width, configure.height);
                    }
                    CLIENT_MESSAGE => {
                        let client = event.client;
                        if client.data.longs[0] as Atom == self.wm_delete {
                            liucast_log::info!("ui::x11", "event WM_DELETE_WINDOW -> Quit");
                            self.events.push_back(UiEvent::Quit);
                        }
                    }
                    _ => {}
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
            liucast_log::debug!("ui::x11", "emitting UiEvent: {event:?}");
        }
        Ok(event)
    }

    /// Reallocates the software framebuffer when the window manager resizes
    /// the window. A failed allocation keeps the previous framebuffer intact.
    fn resize(&mut self, requested_width: c_int, requested_height: c_int) {
        if requested_width <= 0 || requested_height <= 0 {
            return;
        }
        let min_w = scale::to_physical_usize(MIN_WIDTH).max(MIN_WIDTH);
        let min_h = scale::to_physical_usize(MIN_HEIGHT).max(MIN_HEIGHT);
        let new_width = (requested_width as usize).clamp(min_w, MAX_WIDTH);
        let new_height = (requested_height as usize).clamp(min_h, MAX_HEIGHT);
        if new_width == self.width && new_height == self.height {
            return;
        }
        let bytes = new_width * new_height * std::mem::size_of::<u32>();
        // SAFETY: malloc size matches the requested image dimensions; the new
        // XImage takes ownership only when creation succeeds.
        unsafe {
            let data = malloc(bytes).cast::<u32>();
            if data.is_null() {
                liucast_log::warn!(
                    "ui::x11",
                    "resize malloc({bytes}) failed; keeping framebuffer"
                );
                return;
            }
            let screen = (self.api.default_screen)(self.display);
            let image = (self.api.create_image)(
                self.display,
                (self.api.default_visual)(self.display, screen),
                (self.api.default_depth)(self.display, screen) as c_uint,
                2,
                0,
                data.cast(),
                new_width as c_uint,
                new_height as c_uint,
                32,
                0,
            );
            if image.is_null() {
                liucast_log::warn!("ui::x11", "resize XCreateImage failed; keeping framebuffer");
                free(data.cast());
                return;
            }
            if !self.image.is_null() {
                (self.api.destroy_image)(self.image);
            }
            self.pixels = data;
            self.image = image;
            self.width = new_width;
            self.height = new_height;
            liucast_log::info!(
                "ui::x11",
                "window resized to {}x{} ({} bytes)",
                self.width,
                self.height,
                bytes
            );
            self.interaction.request_redraw();
        }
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
        debug_assert_eq!(rendered.pixels.len(), self.width * self.height);
        if !PRESENT_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            liucast_log::info!(
                "ui::x11",
                "first present: {}x{} {} pixels ({} bytes) src_align64={} dst_align64={} widgets={} recording={} status={:?}",
                self.width,
                self.height,
                rendered.pixels.len(),
                rendered.pixels.len() * std::mem::size_of::<u32>(),
                (rendered.pixels.as_ptr() as usize) % 64,
                (self.pixels as usize) % 64,
                snapshot.layout.widgets.len(),
                snapshot.recording,
                snapshot.status
            );
        }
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
        // SAFETY: the XImage owns a malloc allocation of exactly this size;
        // X11 copies the framebuffer during XPutImage.
        unsafe {
            std::ptr::copy_nonoverlapping(
                rendered.pixels.as_ptr(),
                self.pixels,
                self.width * self.height,
            );
            if title != self.last_title {
                if let Ok(c_string) = CString::new(title.as_str()) {
                    (self.api.store_name)(self.display, self.window, c_string.as_ptr());
                    liucast_log::debug!("ui::x11", "window title changed: {title}");
                    self.last_title = title;
                }
            }
            (self.api.put_image)(
                self.display,
                self.window,
                self.gc,
                self.image,
                0,
                0,
                0,
                0,
                self.width as c_uint,
                self.height as c_uint,
            );
            (self.api.flush)(self.display);
        }
        self.interaction.take_redraw();
        Ok(())
    }
}

impl Drop for X11Backend {
    fn drop(&mut self) {
        liucast_log::debug!(
            "ui::x11",
            "closing X11 window=0x{:x} image={:p} gc={:p}",
            self.window,
            self.image,
            self.gc
        );
        // SAFETY: XDestroyImage frees the malloc-backed pixel array; remaining
        // resources are released exactly once against the still-open display.
        unsafe {
            if !self.image.is_null() {
                (self.api.destroy_image)(self.image);
            }
            if !self.gc.is_null() {
                (self.api.free_gc)(self.display, self.gc);
            }
            if self.window != 0 {
                (self.api.destroy_window)(self.display, self.window);
            }
            if !self.display.is_null() {
                (self.api.close_display)(self.display);
            }
        }
        liucast_log::debug!("ui::x11", "X11 backend closed");
    }
}

fn query_scale(api: &Api, display: *mut Display) -> u16 {
    if let Some(explicit) = scale::from_environment() {
        return explicit;
    }
    // SAFETY: display is open; a null resource string means no Xrm database.
    let raw = unsafe { (api.resource_manager_string)(display) };
    if !raw.is_null() {
        let text = unsafe { std::ffi::CStr::from_ptr(raw) }.to_string_lossy();
        if let Some(dpi) = scale::dpi_from_xrm(&text) {
            return scale::from_dpi(dpi);
        }
    }
    100
}
