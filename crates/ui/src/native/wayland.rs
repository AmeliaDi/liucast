//! Native Wayland client using `dlopen("libwayland-client.so.0")`.
//!
//! XWayland can blur a 1× buffer when the compositor scales. This backend
//! presents a physical shm buffer and sets `wl_surface` buffer scale so the
//! window stays sharp. Coordinator must dispatch `NativeBackend` here;
//! until then the module is compiled through `font.rs`.

#![cfg(target_os = "linux")]
#![allow(dead_code)]

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

use super::interaction::{Interaction, Key, Modifiers};
use super::scale;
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
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, length: usize) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
}

use std::ffi::{c_uint, c_ulong};

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const POLLIN: i16 = 1;
const MFD_CLOEXEC: c_uint = 1;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WlMessage {
    name: *const c_char,
    signature: *const c_char,
    types: *const *const WlInterface,
}

#[repr(transparent)]
#[derive(Clone, Copy)]
struct InterfacePtr(*const WlInterface);

unsafe impl Sync for InterfacePtr {}
unsafe impl Send for InterfacePtr {}

#[repr(C)]
struct WlInterface {
    name: *const c_char,
    version: c_int,
    method_count: c_int,
    methods: *const WlMessage,
    event_count: c_int,
    events: *const WlMessage,
}

unsafe impl Sync for WlMessage {}
unsafe impl Sync for WlInterface {}

#[repr(C)]
union WlArgument {
    i: i32,
    u: u32,
    f: i32,
    s: *const c_char,
    o: *mut c_void,
    n: u32,
    a: *mut c_void,
    h: i32,
}

struct Library(*mut c_void);

impl Library {
    fn open() -> Result<Self, UiError> {
        let handle = unsafe { dlopen(c"libwayland-client.so.0".as_ptr(), 1) };
        if handle.is_null() {
            Err(UiError::Unsupported(
                "libwayland-client.so.0 is unavailable",
            ))
        } else {
            Ok(Self(handle))
        }
    }

    fn symbol<T: Copy>(&self, name: &CStr) -> Result<T, UiError> {
        let pointer = unsafe { dlsym(self.0, name.as_ptr()) };
        if pointer.is_null() {
            return Err(UiError::Unsupported("libwayland-client is missing symbols"));
        }
        debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        Ok(unsafe { std::mem::transmute_copy(&pointer) })
    }

    fn interface(&self, name: &CStr) -> Result<*const WlInterface, UiError> {
        let pointer = unsafe { dlsym(self.0, name.as_ptr()) };
        if pointer.is_null() {
            Err(UiError::Unsupported(
                "libwayland-client is missing interfaces",
            ))
        } else {
            Ok(pointer.cast())
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            let _ = dlclose(self.0);
        }
    }
}

struct Api {
    library: Library,
    display_connect: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    display_disconnect: unsafe extern "C" fn(*mut c_void),
    display_get_fd: unsafe extern "C" fn(*mut c_void) -> c_int,
    display_dispatch_pending: unsafe extern "C" fn(*mut c_void) -> c_int,
    display_roundtrip: unsafe extern "C" fn(*mut c_void) -> c_int,
    display_flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    display_prepare_read: unsafe extern "C" fn(*mut c_void) -> c_int,
    display_read_events: unsafe extern "C" fn(*mut c_void) -> c_int,
    display_cancel_read: unsafe extern "C" fn(*mut c_void),
    proxy_marshal_array_flags: unsafe extern "C" fn(
        *mut c_void,
        u32,
        *const WlInterface,
        u32,
        u32,
        *mut WlArgument,
    ) -> *mut c_void,
    proxy_add_listener:
        unsafe extern "C" fn(*mut c_void, *const *const c_void, *mut c_void) -> c_int,
    proxy_destroy: unsafe extern "C" fn(*mut c_void),
    proxy_get_version: unsafe extern "C" fn(*mut c_void) -> u32,
    wl_display_interface: *const WlInterface,
    wl_registry_interface: *const WlInterface,
    wl_compositor_interface: *const WlInterface,
    wl_shm_interface: *const WlInterface,
    wl_shm_pool_interface: *const WlInterface,
    wl_buffer_interface: *const WlInterface,
    wl_surface_interface: *const WlInterface,
    wl_seat_interface: *const WlInterface,
    wl_pointer_interface: *const WlInterface,
    wl_keyboard_interface: *const WlInterface,
    wl_output_interface: *const WlInterface,
}

impl Api {
    fn load() -> Result<Self, UiError> {
        let library = Library::open()?;
        Ok(Self {
            display_connect: library.symbol(c"wl_display_connect")?,
            display_disconnect: library.symbol(c"wl_display_disconnect")?,
            display_get_fd: library.symbol(c"wl_display_get_fd")?,
            display_dispatch_pending: library.symbol(c"wl_display_dispatch_pending")?,
            display_roundtrip: library.symbol(c"wl_display_roundtrip")?,
            display_flush: library.symbol(c"wl_display_flush")?,
            display_prepare_read: library.symbol(c"wl_display_prepare_read")?,
            display_read_events: library.symbol(c"wl_display_read_events")?,
            display_cancel_read: library.symbol(c"wl_display_cancel_read")?,
            proxy_marshal_array_flags: library.symbol(c"wl_proxy_marshal_array_flags")?,
            proxy_add_listener: library.symbol(c"wl_proxy_add_listener")?,
            proxy_destroy: library.symbol(c"wl_proxy_destroy")?,
            proxy_get_version: library.symbol(c"wl_proxy_get_version")?,
            wl_display_interface: library.interface(c"wl_display_interface")?,
            wl_registry_interface: library.interface(c"wl_registry_interface")?,
            wl_compositor_interface: library.interface(c"wl_compositor_interface")?,
            wl_shm_interface: library.interface(c"wl_shm_interface")?,
            wl_shm_pool_interface: library.interface(c"wl_shm_pool_interface")?,
            wl_buffer_interface: library.interface(c"wl_buffer_interface")?,
            wl_surface_interface: library.interface(c"wl_surface_interface")?,
            wl_seat_interface: library.interface(c"wl_seat_interface")?,
            wl_pointer_interface: library.interface(c"wl_pointer_interface")?,
            wl_keyboard_interface: library.interface(c"wl_keyboard_interface")?,
            wl_output_interface: library.interface(c"wl_output_interface")?,
            library,
        })
    }
}

// xdg-shell interfaces are not exported by libwayland-client; they are
// described here so marshal can create desktop windows.
static XDG_WM_BASE_DESTROY: WlMessage = WlMessage {
    name: c"destroy".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_WM_BASE_CREATE_POSITIONER_TYPES: [InterfacePtr; 1] =
    [InterfacePtr(&raw const XDG_POSITIONER)];
static XDG_WM_BASE_CREATE_POSITIONER: WlMessage = WlMessage {
    name: c"create_positioner".as_ptr(),
    signature: c"n".as_ptr(),
    types: XDG_WM_BASE_CREATE_POSITIONER_TYPES.as_ptr().cast(),
};
static XDG_WM_BASE_GET_XDG_SURFACE_TYPES: [InterfacePtr; 2] = [
    InterfacePtr(&raw const XDG_SURFACE),
    InterfacePtr(ptr::null()),
];
static XDG_WM_BASE_GET_XDG_SURFACE: WlMessage = WlMessage {
    name: c"get_xdg_surface".as_ptr(),
    signature: c"no".as_ptr(),
    types: XDG_WM_BASE_GET_XDG_SURFACE_TYPES.as_ptr().cast(),
};
static XDG_WM_BASE_PONG: WlMessage = WlMessage {
    name: c"pong".as_ptr(),
    signature: c"u".as_ptr(),
    types: ptr::null(),
};
static XDG_WM_BASE_PING: WlMessage = WlMessage {
    name: c"ping".as_ptr(),
    signature: c"u".as_ptr(),
    types: ptr::null(),
};
static XDG_WM_BASE_REQUESTS: [WlMessage; 4] = [
    XDG_WM_BASE_DESTROY,
    XDG_WM_BASE_CREATE_POSITIONER,
    XDG_WM_BASE_GET_XDG_SURFACE,
    XDG_WM_BASE_PONG,
];
static XDG_WM_BASE_EVENTS: [WlMessage; 1] = [XDG_WM_BASE_PING];
static XDG_WM_BASE: WlInterface = WlInterface {
    name: c"xdg_wm_base".as_ptr(),
    version: 1,
    method_count: 4,
    methods: XDG_WM_BASE_REQUESTS.as_ptr(),
    event_count: 1,
    events: XDG_WM_BASE_EVENTS.as_ptr(),
};

static XDG_POSITIONER: WlInterface = WlInterface {
    name: c"xdg_positioner".as_ptr(),
    version: 1,
    method_count: 0,
    methods: ptr::null(),
    event_count: 0,
    events: ptr::null(),
};

static XDG_SURFACE_DESTROY: WlMessage = WlMessage {
    name: c"destroy".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_SURFACE_GET_TOPLEVEL_TYPES: [InterfacePtr; 1] = [InterfacePtr(&raw const XDG_TOPLEVEL)];
static XDG_SURFACE_GET_TOPLEVEL: WlMessage = WlMessage {
    name: c"get_toplevel".as_ptr(),
    signature: c"n".as_ptr(),
    types: XDG_SURFACE_GET_TOPLEVEL_TYPES.as_ptr().cast(),
};
static XDG_SURFACE_GET_POPUP_TYPES: [InterfacePtr; 3] = [
    InterfacePtr(&raw const XDG_POPUP),
    InterfacePtr(&raw const XDG_SURFACE),
    InterfacePtr(&raw const XDG_POSITIONER),
];
static XDG_SURFACE_GET_POPUP: WlMessage = WlMessage {
    name: c"get_popup".as_ptr(),
    signature: c"n?oo".as_ptr(),
    types: XDG_SURFACE_GET_POPUP_TYPES.as_ptr().cast(),
};
static XDG_SURFACE_SET_WINDOW_GEOMETRY: WlMessage = WlMessage {
    name: c"set_window_geometry".as_ptr(),
    signature: c"iiii".as_ptr(),
    types: ptr::null(),
};
static XDG_SURFACE_ACK_CONFIGURE: WlMessage = WlMessage {
    name: c"ack_configure".as_ptr(),
    signature: c"u".as_ptr(),
    types: ptr::null(),
};
static XDG_SURFACE_CONFIGURE: WlMessage = WlMessage {
    name: c"configure".as_ptr(),
    signature: c"u".as_ptr(),
    types: ptr::null(),
};
static XDG_SURFACE_REQUESTS: [WlMessage; 5] = [
    XDG_SURFACE_DESTROY,
    XDG_SURFACE_GET_TOPLEVEL,
    XDG_SURFACE_GET_POPUP,
    XDG_SURFACE_SET_WINDOW_GEOMETRY,
    XDG_SURFACE_ACK_CONFIGURE,
];
static XDG_SURFACE_EVENTS: [WlMessage; 1] = [XDG_SURFACE_CONFIGURE];
static XDG_SURFACE: WlInterface = WlInterface {
    name: c"xdg_surface".as_ptr(),
    version: 1,
    method_count: 5,
    methods: XDG_SURFACE_REQUESTS.as_ptr(),
    event_count: 1,
    events: XDG_SURFACE_EVENTS.as_ptr(),
};

static XDG_POPUP: WlInterface = WlInterface {
    name: c"xdg_popup".as_ptr(),
    version: 1,
    method_count: 0,
    methods: ptr::null(),
    event_count: 0,
    events: ptr::null(),
};

static XDG_TOPLEVEL_DESTROY: WlMessage = WlMessage {
    name: c"destroy".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_SET_PARENT_TYPES: [InterfacePtr; 1] = [InterfacePtr(&raw const XDG_TOPLEVEL)];
static XDG_TOPLEVEL_SET_PARENT: WlMessage = WlMessage {
    name: c"set_parent".as_ptr(),
    signature: c"?o".as_ptr(),
    types: XDG_TOPLEVEL_SET_PARENT_TYPES.as_ptr().cast(),
};
static XDG_TOPLEVEL_SET_TITLE: WlMessage = WlMessage {
    name: c"set_title".as_ptr(),
    signature: c"s".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_SET_APP_ID: WlMessage = WlMessage {
    name: c"set_app_id".as_ptr(),
    signature: c"s".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_SHOW_WINDOW_MENU_TYPES: [InterfacePtr; 1] = [InterfacePtr(ptr::null())];
static XDG_TOPLEVEL_SHOW_WINDOW_MENU: WlMessage = WlMessage {
    name: c"show_window_menu".as_ptr(),
    signature: c"ouii".as_ptr(),
    types: XDG_TOPLEVEL_SHOW_WINDOW_MENU_TYPES.as_ptr().cast(),
};
static XDG_TOPLEVEL_MOVE_TYPES: [InterfacePtr; 1] = [InterfacePtr(ptr::null())];
static XDG_TOPLEVEL_MOVE: WlMessage = WlMessage {
    name: c"move".as_ptr(),
    signature: c"ou".as_ptr(),
    types: XDG_TOPLEVEL_MOVE_TYPES.as_ptr().cast(),
};
static XDG_TOPLEVEL_RESIZE_TYPES: [InterfacePtr; 1] = [InterfacePtr(ptr::null())];
static XDG_TOPLEVEL_RESIZE: WlMessage = WlMessage {
    name: c"resize".as_ptr(),
    signature: c"ouu".as_ptr(),
    types: XDG_TOPLEVEL_RESIZE_TYPES.as_ptr().cast(),
};
static XDG_TOPLEVEL_SET_MAX_SIZE: WlMessage = WlMessage {
    name: c"set_max_size".as_ptr(),
    signature: c"ii".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_SET_MIN_SIZE: WlMessage = WlMessage {
    name: c"set_min_size".as_ptr(),
    signature: c"ii".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_SET_MAXIMIZED: WlMessage = WlMessage {
    name: c"set_maximized".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_UNSET_MAXIMIZED: WlMessage = WlMessage {
    name: c"unset_maximized".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_SET_FULLSCREEN_TYPES: [InterfacePtr; 1] = [InterfacePtr(ptr::null())];
static XDG_TOPLEVEL_SET_FULLSCREEN: WlMessage = WlMessage {
    name: c"set_fullscreen".as_ptr(),
    signature: c"?o".as_ptr(),
    types: XDG_TOPLEVEL_SET_FULLSCREEN_TYPES.as_ptr().cast(),
};
static XDG_TOPLEVEL_UNSET_FULLSCREEN: WlMessage = WlMessage {
    name: c"unset_fullscreen".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_SET_MINIMIZED: WlMessage = WlMessage {
    name: c"set_minimized".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_CONFIGURE: WlMessage = WlMessage {
    name: c"configure".as_ptr(),
    signature: c"iia".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_CLOSE: WlMessage = WlMessage {
    name: c"close".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static XDG_TOPLEVEL_REQUESTS: [WlMessage; 14] = [
    XDG_TOPLEVEL_DESTROY,
    XDG_TOPLEVEL_SET_PARENT,
    XDG_TOPLEVEL_SET_TITLE,
    XDG_TOPLEVEL_SET_APP_ID,
    XDG_TOPLEVEL_SHOW_WINDOW_MENU,
    XDG_TOPLEVEL_MOVE,
    XDG_TOPLEVEL_RESIZE,
    XDG_TOPLEVEL_SET_MAX_SIZE,
    XDG_TOPLEVEL_SET_MIN_SIZE,
    XDG_TOPLEVEL_SET_MAXIMIZED,
    XDG_TOPLEVEL_UNSET_MAXIMIZED,
    XDG_TOPLEVEL_SET_FULLSCREEN,
    XDG_TOPLEVEL_UNSET_FULLSCREEN,
    XDG_TOPLEVEL_SET_MINIMIZED,
];
static XDG_TOPLEVEL_EVENTS: [WlMessage; 2] = [XDG_TOPLEVEL_CONFIGURE, XDG_TOPLEVEL_CLOSE];
static XDG_TOPLEVEL: WlInterface = WlInterface {
    name: c"xdg_toplevel".as_ptr(),
    version: 1,
    method_count: 14,
    methods: XDG_TOPLEVEL_REQUESTS.as_ptr(),
    event_count: 2,
    events: XDG_TOPLEVEL_EVENTS.as_ptr(),
};

struct Shared {
    compositor_name: u32,
    compositor_version: u32,
    shm_name: u32,
    shm_version: u32,
    seat_name: u32,
    seat_version: u32,
    wm_base_name: u32,
    wm_base_version: u32,
    output_scale: i32,
    configured: bool,
    closed: bool,
    pending_serial: u32,
    ping_serial: Option<u32>,
    acked_serial: u32,
    logical_w: i32,
    logical_h: i32,
    pointer_x: i32,
    pointer_y: i32,
    mods: Modifiers,
    events: VecDeque<RawInput>,
}

enum RawInput {
    Key(Key, Modifiers),
    PointerDown(i32, i32, Modifiers),
    ContextClick(i32, i32),
    PointerMove(i32, i32),
    PointerUp(i32, i32),
    PanStart(i32, i32),
    PanEnd,
    Wheel(i32, i32, i32),
    Resize(i32, i32),
}

pub(crate) struct WaylandBackend {
    api: Api,
    display: *mut c_void,
    registry: *mut c_void,
    compositor: *mut c_void,
    shm: *mut c_void,
    seat: *mut c_void,
    pointer: *mut c_void,
    keyboard: *mut c_void,
    wm_base: *mut c_void,
    surface: *mut c_void,
    xdg_surface: *mut c_void,
    toplevel: *mut c_void,
    buffer: *mut c_void,
    pool: *mut c_void,
    shm_fd: c_int,
    pixels: *mut u32,
    map_len: usize,
    shared: Box<Shared>,
    hitmap: HitMap,
    interaction: Interaction,
    events: VecDeque<UiEvent>,
    last_title: String,
    width: usize,
    height: usize,
    logical_width: usize,
    logical_height: usize,
}

impl WaylandBackend {
    pub(crate) fn available() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some() && Library::open().is_ok()
    }

    pub(crate) fn open() -> Result<Self, UiError> {
        let api = Api::load()?;
        let display = unsafe { (api.display_connect)(ptr::null()) };
        if display.is_null() {
            return Err(UiError::Unsupported("Wayland display is unavailable"));
        }
        let mut backend = Self {
            api,
            display,
            registry: ptr::null_mut(),
            compositor: ptr::null_mut(),
            shm: ptr::null_mut(),
            seat: ptr::null_mut(),
            pointer: ptr::null_mut(),
            keyboard: ptr::null_mut(),
            wm_base: ptr::null_mut(),
            surface: ptr::null_mut(),
            xdg_surface: ptr::null_mut(),
            toplevel: ptr::null_mut(),
            buffer: ptr::null_mut(),
            pool: ptr::null_mut(),
            shm_fd: -1,
            pixels: ptr::null_mut(),
            map_len: 0,
            shared: Box::new(Shared {
                compositor_name: 0,
                compositor_version: 0,
                shm_name: 0,
                shm_version: 0,
                seat_name: 0,
                seat_version: 0,
                wm_base_name: 0,
                wm_base_version: 0,
                output_scale: 1,
                configured: false,
                closed: false,
                pending_serial: 0,
                ping_serial: None,
                acked_serial: 0,
                logical_w: WIDE_WIDTH as i32,
                logical_h: WIDE_HEIGHT as i32,
                pointer_x: 0,
                pointer_y: 0,
                mods: Modifiers::default(),
                events: VecDeque::new(),
            }),
            hitmap: HitMap::default(),
            interaction: Interaction::new(),
            events: VecDeque::new(),
            last_title: String::new(),
            width: WIDE_WIDTH,
            height: WIDE_HEIGHT,
            logical_width: WIDE_WIDTH,
            logical_height: WIDE_HEIGHT,
        };
        backend.bind_globals()?;
        backend.create_window()?;
        Ok(backend)
    }

    fn bind_globals(&mut self) -> Result<(), UiError> {
        let data = (&mut *self.shared) as *mut Shared as *mut c_void;
        unsafe {
            let mut args = [WlArgument { n: 0 }];
            self.registry = (self.api.proxy_marshal_array_flags)(
                self.display,
                1,
                self.api.wl_registry_interface,
                (self.api.proxy_get_version)(self.display),
                0,
                args.as_mut_ptr(),
            );
            if self.registry.is_null() {
                return Err(UiError::Unsupported("Wayland registry is unavailable"));
            }
            (self.api.proxy_add_listener)(self.registry, REGISTRY_LISTENER.0.as_ptr(), data);
            (self.api.display_roundtrip)(self.display);
            if self.shared.compositor_name == 0
                || self.shared.shm_name == 0
                || self.shared.wm_base_name == 0
            {
                return Err(UiError::Unsupported(
                    "Wayland compositor/shm/xdg_wm_base missing",
                ));
            }
            self.compositor = registry_bind(
                &self.api,
                self.registry,
                self.shared.compositor_name,
                self.api.wl_compositor_interface,
                self.shared.compositor_version.min(4),
            );
            self.shm = registry_bind(
                &self.api,
                self.registry,
                self.shared.shm_name,
                self.api.wl_shm_interface,
                self.shared.shm_version.min(1),
            );
            self.wm_base = registry_bind(
                &self.api,
                self.registry,
                self.shared.wm_base_name,
                &raw const XDG_WM_BASE,
                self.shared.wm_base_version.min(1),
            );
            if self.shared.seat_name != 0 {
                self.seat = registry_bind(
                    &self.api,
                    self.registry,
                    self.shared.seat_name,
                    self.api.wl_seat_interface,
                    self.shared.seat_version.min(5),
                );
            }
            if self.compositor.is_null() || self.shm.is_null() || self.wm_base.is_null() {
                return Err(UiError::Unsupported("Wayland bind failed"));
            }
            (self.api.proxy_add_listener)(self.shm, SHM_LISTENER.0.as_ptr(), data);
            (self.api.proxy_add_listener)(self.wm_base, WM_BASE_LISTENER.0.as_ptr(), data);
            if !self.seat.is_null() {
                (self.api.proxy_add_listener)(self.seat, SEAT_LISTENER.0.as_ptr(), data);
            }
            (self.api.display_roundtrip)(self.display);
        }
        Ok(())
    }

    fn create_window(&mut self) -> Result<(), UiError> {
        let data = (&mut *self.shared) as *mut Shared as *mut c_void;
        unsafe {
            let mut surface_args = [WlArgument { n: 0 }];
            self.surface = (self.api.proxy_marshal_array_flags)(
                self.compositor,
                0,
                self.api.wl_surface_interface,
                (self.api.proxy_get_version)(self.compositor),
                0,
                surface_args.as_mut_ptr(),
            );
            let mut xdg_args = [WlArgument { n: 0 }, WlArgument { o: self.surface }];
            self.xdg_surface = (self.api.proxy_marshal_array_flags)(
                self.wm_base,
                2,
                &raw const XDG_SURFACE,
                1,
                0,
                xdg_args.as_mut_ptr(),
            );
            let mut top_args = [WlArgument { n: 0 }];
            self.toplevel = (self.api.proxy_marshal_array_flags)(
                self.xdg_surface,
                1,
                &raw const XDG_TOPLEVEL,
                1,
                0,
                top_args.as_mut_ptr(),
            );
            if self.surface.is_null() || self.xdg_surface.is_null() || self.toplevel.is_null() {
                return Err(UiError::Unsupported("Wayland window creation failed"));
            }
            let title = CString::new("LiuCast - estudio local").unwrap();
            let mut title_args = [WlArgument { s: title.as_ptr() }];
            (self.api.proxy_marshal_array_flags)(
                self.toplevel,
                2,
                ptr::null(),
                1,
                0,
                title_args.as_mut_ptr(),
            );
            let app = CString::new("liucast").unwrap();
            let mut app_args = [WlArgument { s: app.as_ptr() }];
            (self.api.proxy_marshal_array_flags)(
                self.toplevel,
                3,
                ptr::null(),
                1,
                0,
                app_args.as_mut_ptr(),
            );
            let mut min_args = [
                WlArgument {
                    i: MIN_WIDTH as i32,
                },
                WlArgument {
                    i: MIN_HEIGHT as i32,
                },
            ];
            (self.api.proxy_marshal_array_flags)(
                self.toplevel,
                8,
                ptr::null(),
                1,
                0,
                min_args.as_mut_ptr(),
            );
            (self.api.proxy_add_listener)(self.surface, SURFACE_LISTENER.0.as_ptr(), data);
            (self.api.proxy_add_listener)(self.xdg_surface, XDG_SURFACE_LISTENER.0.as_ptr(), data);
            (self.api.proxy_add_listener)(self.toplevel, TOPLEVEL_LISTENER.0.as_ptr(), data);
            // First commit without a buffer so the compositor can configure.
            (self.api.proxy_marshal_array_flags)(
                self.surface,
                6,
                ptr::null(),
                (self.api.proxy_get_version)(self.surface),
                0,
                ptr::null_mut(),
            );
            (self.api.display_roundtrip)(self.display);
            if !self.seat.is_null() {
                self.attach_seat(data);
            }
        }
        let scale = scale::from_environment()
            .unwrap_or_else(|| scale::from_buffer_scale(self.shared.output_scale));
        scale::set_percent(scale);
        self.logical_width = WIDE_WIDTH;
        self.logical_height = WIDE_HEIGHT;
        let (phys_w, phys_h) = scale::physical_size(self.logical_width, self.logical_height);
        self.resize_buffer(phys_w, phys_h)?;
        self.shared.configured = true;
        Ok(())
    }

    unsafe fn attach_seat(&mut self, data: *mut c_void) {
        let mut pointer_args = [WlArgument { n: 0 }];
        self.pointer = (self.api.proxy_marshal_array_flags)(
            self.seat,
            0,
            self.api.wl_pointer_interface,
            (self.api.proxy_get_version)(self.seat),
            0,
            pointer_args.as_mut_ptr(),
        );
        let mut keyboard_args = [WlArgument { n: 0 }];
        self.keyboard = (self.api.proxy_marshal_array_flags)(
            self.seat,
            1,
            self.api.wl_keyboard_interface,
            (self.api.proxy_get_version)(self.seat),
            0,
            keyboard_args.as_mut_ptr(),
        );
        if !self.pointer.is_null() {
            (self.api.proxy_add_listener)(self.pointer, POINTER_LISTENER.0.as_ptr(), data);
        }
        if !self.keyboard.is_null() {
            (self.api.proxy_add_listener)(self.keyboard, KEYBOARD_LISTENER.0.as_ptr(), data);
        }
    }

    fn resize_buffer(&mut self, width: usize, height: usize) -> Result<(), UiError> {
        let width = width.clamp(MIN_WIDTH, MAX_WIDTH);
        let height = height.clamp(MIN_HEIGHT, MAX_HEIGHT);
        let stride = width * 4;
        let bytes = stride * height;
        unsafe {
            if !self.buffer.is_null() {
                (self.api.proxy_destroy)(self.buffer);
                self.buffer = ptr::null_mut();
            }
            if !self.pool.is_null() {
                (self.api.proxy_destroy)(self.pool);
                self.pool = ptr::null_mut();
            }
            if !self.pixels.is_null() {
                munmap(self.pixels.cast(), self.map_len);
                self.pixels = ptr::null_mut();
            }
            if self.shm_fd >= 0 {
                close(self.shm_fd);
                self.shm_fd = -1;
            }
            let fd = memfd_create(c"liucast-ui".as_ptr(), MFD_CLOEXEC);
            if fd < 0 || ftruncate(fd, bytes as i64) != 0 {
                return Err(UiError::Unsupported("Wayland shm allocation failed"));
            }
            let map = mmap(
                ptr::null_mut(),
                bytes,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                fd,
                0,
            );
            if map as isize == -1 {
                close(fd);
                return Err(UiError::Unsupported("Wayland shm mmap failed"));
            }
            let mut pool_args = [
                WlArgument { n: 0 },
                WlArgument { h: fd },
                WlArgument { i: bytes as i32 },
            ];
            self.pool = (self.api.proxy_marshal_array_flags)(
                self.shm,
                0,
                self.api.wl_shm_pool_interface,
                1,
                0,
                pool_args.as_mut_ptr(),
            );
            let mut buffer_args = [
                WlArgument { n: 0 },
                WlArgument { i: 0 },
                WlArgument { i: width as i32 },
                WlArgument { i: height as i32 },
                WlArgument { i: stride as i32 },
                WlArgument { u: 1 },
            ];
            self.buffer = (self.api.proxy_marshal_array_flags)(
                self.pool,
                0,
                self.api.wl_buffer_interface,
                1,
                0,
                buffer_args.as_mut_ptr(),
            );
            if self.pool.is_null() || self.buffer.is_null() {
                munmap(map, bytes);
                close(fd);
                return Err(UiError::Unsupported("Wayland buffer creation failed"));
            }
            self.shm_fd = fd;
            self.pixels = map.cast();
            self.map_len = bytes;
            self.width = width;
            self.height = height;
            let factor = (scale::percent() / 100).max(1) as i32;
            if (self.api.proxy_get_version)(self.surface) >= 3 {
                let mut scale_args = [WlArgument { i: factor }];
                (self.api.proxy_marshal_array_flags)(
                    self.surface,
                    8,
                    ptr::null(),
                    (self.api.proxy_get_version)(self.surface),
                    0,
                    scale_args.as_mut_ptr(),
                );
            }
        }
        Ok(())
    }

    pub(crate) fn take_redraw(&mut self) -> bool {
        self.interaction.take_redraw()
    }

    pub(crate) fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError> {
        self.dispatch()?;
        self.pong_and_ack();
        if self.shared.closed {
            self.events.push_back(UiEvent::Quit);
            self.shared.closed = false;
        }
        if self.shared.logical_w > 0 && self.shared.logical_h > 0 {
            let logical_w = self.shared.logical_w as usize;
            let logical_h = self.shared.logical_h as usize;
            if logical_w != self.logical_width || logical_h != self.logical_height {
                self.logical_width = logical_w.clamp(MIN_WIDTH, MAX_WIDTH);
                self.logical_height = logical_h.clamp(MIN_HEIGHT, MAX_HEIGHT);
                let (phys_w, phys_h) =
                    scale::physical_size(self.logical_width, self.logical_height);
                let _ = self.resize_buffer(phys_w, phys_h);
                self.interaction.request_redraw();
            }
        }
        while let Some(input) = self.shared.events.pop_front() {
            let scale_ptr = |x: i32, y: i32| (scale::to_physical(x), scale::to_physical(y));
            match input {
                RawInput::Key(key, mods) => {
                    self.interaction.key_with(key, mods, &mut self.events);
                }
                RawInput::PointerDown(x, y, mods) => {
                    let (x, y) = scale_ptr(x, y);
                    self.interaction
                        .pointer_down_with(&self.hitmap, x, y, mods, &mut self.events);
                }
                RawInput::ContextClick(x, y) => {
                    let (x, y) = scale_ptr(x, y);
                    self.interaction
                        .context_click(&self.hitmap, x, y, &mut self.events);
                }
                RawInput::PointerMove(x, y) => {
                    let (x, y) = scale_ptr(x, y);
                    self.interaction
                        .pointer_move(&self.hitmap, x, y, &mut self.events);
                }
                RawInput::PointerUp(x, y) => {
                    let (x, y) = scale_ptr(x, y);
                    self.interaction
                        .pointer_release(&self.hitmap, x, y, &mut self.events);
                }
                RawInput::PanStart(x, y) => {
                    let (x, y) = scale_ptr(x, y);
                    self.interaction.pan_start(&self.hitmap, x, y);
                }
                RawInput::PanEnd => self.interaction.pan_end(),
                RawInput::Wheel(x, y, delta) => {
                    let (x, y) = scale_ptr(x, y);
                    self.interaction
                        .wheel(&self.hitmap, x, y, delta, &mut self.events);
                }
                RawInput::Resize(w, h) => {
                    self.shared.logical_w = w;
                    self.shared.logical_h = h;
                }
            }
        }
        Ok(self.events.pop_front())
    }

    fn pong_and_ack(&mut self) {
        unsafe {
            if let Some(serial) = self.shared.ping_serial.take() {
                let mut args = [WlArgument { u: serial }];
                (self.api.proxy_marshal_array_flags)(
                    self.wm_base,
                    3,
                    ptr::null(),
                    1,
                    0,
                    args.as_mut_ptr(),
                );
            }
            if self.shared.configured && self.shared.pending_serial != self.shared.acked_serial {
                let mut args = [WlArgument {
                    u: self.shared.pending_serial,
                }];
                (self.api.proxy_marshal_array_flags)(
                    self.xdg_surface,
                    4,
                    ptr::null(),
                    1,
                    0,
                    args.as_mut_ptr(),
                );
                self.shared.acked_serial = self.shared.pending_serial;
            }
        }
    }

    fn dispatch(&mut self) -> Result<(), UiError> {
        unsafe {
            (self.api.display_dispatch_pending)(self.display);
            if (self.api.display_prepare_read)(self.display) != 0 {
                (self.api.display_dispatch_pending)(self.display);
                return Ok(());
            }
            (self.api.display_flush)(self.display);
            let mut fd = PollFd {
                fd: (self.api.display_get_fd)(self.display),
                events: POLLIN,
                revents: 0,
            };
            let ready = poll(&mut fd, 1, 0);
            if ready > 0 {
                (self.api.display_read_events)(self.display);
                (self.api.display_dispatch_pending)(self.display);
            } else {
                (self.api.display_cancel_read)(self.display);
            }
        }
        Ok(())
    }

    pub(crate) fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        self.interaction
            .set_design_lut_editing(snapshot.design_lut_editor.is_some());
        self.interaction
            .set_design_oauth_editing(snapshot.design_oauth.configuration.is_some());
        self.interaction
            .set_design_stream_keys_editing(snapshot.design_stream_keys.is_some());
        self.pong_and_ack();
        self.interaction.set_design_mode(
            snapshot.design_state.is_some(),
            [self.width as u32, self.height as u32],
        );
        let rendered = try_render_ui_sized(snapshot, self.width, self.height)?;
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
        if self.pixels.is_null() {
            return Err(UiError::Unsupported("Wayland framebuffer is unavailable"));
        }
        unsafe {
            ptr::copy_nonoverlapping(
                rendered.pixels.as_ptr(),
                self.pixels,
                self.width * self.height,
            );
            let mut attach = [
                WlArgument { o: self.buffer },
                WlArgument { i: 0 },
                WlArgument { i: 0 },
            ];
            (self.api.proxy_marshal_array_flags)(
                self.surface,
                1,
                ptr::null(),
                (self.api.proxy_get_version)(self.surface),
                0,
                attach.as_mut_ptr(),
            );
            let mut damage = [
                WlArgument { i: 0 },
                WlArgument { i: 0 },
                WlArgument {
                    i: self.logical_width as i32,
                },
                WlArgument {
                    i: self.logical_height as i32,
                },
            ];
            (self.api.proxy_marshal_array_flags)(
                self.surface,
                2,
                ptr::null(),
                (self.api.proxy_get_version)(self.surface),
                0,
                damage.as_mut_ptr(),
            );
            (self.api.proxy_marshal_array_flags)(
                self.surface,
                6,
                ptr::null(),
                (self.api.proxy_get_version)(self.surface),
                0,
                ptr::null_mut(),
            );
            (self.api.display_flush)(self.display);
        }
        self.interaction.take_redraw();
        Ok(())
    }
}

impl Drop for WaylandBackend {
    fn drop(&mut self) {
        unsafe {
            if !self.buffer.is_null() {
                (self.api.proxy_destroy)(self.buffer);
            }
            if !self.pool.is_null() {
                (self.api.proxy_destroy)(self.pool);
            }
            if !self.pixels.is_null() {
                munmap(self.pixels.cast(), self.map_len);
            }
            if self.shm_fd >= 0 {
                close(self.shm_fd);
            }
            if !self.display.is_null() {
                (self.api.display_disconnect)(self.display);
            }
        }
    }
}

unsafe fn registry_bind(
    api: &Api,
    registry: *mut c_void,
    name: u32,
    interface: *const WlInterface,
    version: u32,
) -> *mut c_void {
    let iface_name = (*interface).name;
    let mut args = [
        WlArgument { u: name },
        WlArgument { s: iface_name },
        WlArgument { u: version },
        WlArgument { n: 0 },
    ];
    (api.proxy_marshal_array_flags)(registry, 0, interface, version, 0, args.as_mut_ptr())
}

unsafe extern "C" fn registry_global(
    data: *mut c_void,
    _registry: *mut c_void,
    name: u32,
    interface: *const c_char,
    version: u32,
) {
    let shared = &mut *(data as *mut Shared);
    if interface.is_null() {
        return;
    }
    let Ok(label) = CStr::from_ptr(interface).to_str() else {
        return;
    };
    match label {
        "wl_compositor" => {
            shared.compositor_name = name;
            shared.compositor_version = version;
        }
        "wl_shm" => {
            shared.shm_name = name;
            shared.shm_version = version;
        }
        "wl_seat" => {
            shared.seat_name = name;
            shared.seat_version = version;
        }
        "xdg_wm_base" => {
            shared.wm_base_name = name;
            shared.wm_base_version = version;
        }
        "wl_output" => {
            let _ = version;
        }
        _ => {}
    }
}

unsafe extern "C" fn registry_remove(_data: *mut c_void, _registry: *mut c_void, _name: u32) {}

unsafe extern "C" fn shm_format(_data: *mut c_void, _shm: *mut c_void, _format: u32) {}

unsafe extern "C" fn wm_base_ping(data: *mut c_void, wm_base: *mut c_void, serial: u32) {
    let _ = data;
    let _ = (wm_base, serial);
    // pong is marshalled from the backend after dispatch; store serial.
    let shared = &mut *(data as *mut Shared);
    shared.ping_serial = Some(serial);
}

unsafe extern "C" fn seat_capabilities(data: *mut c_void, _seat: *mut c_void, _caps: u32) {
    let _ = data;
}

unsafe extern "C" fn seat_name(_data: *mut c_void, _seat: *mut c_void, _name: *const c_char) {}

unsafe extern "C" fn surface_enter(
    _data: *mut c_void,
    _surface: *mut c_void,
    _output: *mut c_void,
) {
}

unsafe extern "C" fn surface_leave(
    _data: *mut c_void,
    _surface: *mut c_void,
    _output: *mut c_void,
) {
}

unsafe extern "C" fn surface_preferred_scale(
    data: *mut c_void,
    _surface: *mut c_void,
    factor: i32,
) {
    let shared = &mut *(data as *mut Shared);
    if factor > 0 {
        shared.output_scale = factor;
    }
}

unsafe extern "C" fn surface_preferred_transform(
    _data: *mut c_void,
    _surface: *mut c_void,
    _transform: u32,
) {
}

unsafe extern "C" fn xdg_surface_configure(data: *mut c_void, _xdg: *mut c_void, serial: u32) {
    let shared = &mut *(data as *mut Shared);
    shared.pending_serial = serial;
    shared.configured = true;
}

unsafe extern "C" fn toplevel_configure(
    data: *mut c_void,
    _toplevel: *mut c_void,
    width: i32,
    height: i32,
    _states: *mut c_void,
) {
    let shared = &mut *(data as *mut Shared);
    if width > 0 && height > 0 {
        shared.logical_w = width;
        shared.logical_h = height;
        shared.events.push_back(RawInput::Resize(width, height));
    }
}

unsafe extern "C" fn toplevel_close(data: *mut c_void, _toplevel: *mut c_void) {
    let shared = &mut *(data as *mut Shared);
    shared.closed = true;
}

fn fixed_to_i32(value: i32) -> i32 {
    value / 256
}

unsafe extern "C" fn pointer_enter(
    data: *mut c_void,
    _pointer: *mut c_void,
    _serial: u32,
    _surface: *mut c_void,
    x: i32,
    y: i32,
) {
    let shared = &mut *(data as *mut Shared);
    shared.pointer_x = fixed_to_i32(x);
    shared.pointer_y = fixed_to_i32(y);
}

unsafe extern "C" fn pointer_leave(
    _data: *mut c_void,
    _pointer: *mut c_void,
    _serial: u32,
    _surface: *mut c_void,
) {
}

unsafe extern "C" fn pointer_motion(
    data: *mut c_void,
    _pointer: *mut c_void,
    _time: u32,
    x: i32,
    y: i32,
) {
    let shared = &mut *(data as *mut Shared);
    shared.pointer_x = fixed_to_i32(x);
    shared.pointer_y = fixed_to_i32(y);
    shared
        .events
        .push_back(RawInput::PointerMove(shared.pointer_x, shared.pointer_y));
}

unsafe extern "C" fn pointer_button(
    data: *mut c_void,
    _pointer: *mut c_void,
    _serial: u32,
    _time: u32,
    button: u32,
    state: u32,
) {
    let shared = &mut *(data as *mut Shared);
    let (x, y) = (shared.pointer_x, shared.pointer_y);
    match (button, state) {
        (0x110, 1) => shared
            .events
            .push_back(RawInput::PointerDown(x, y, shared.mods)),
        (0x110, 0) => shared.events.push_back(RawInput::PointerUp(x, y)),
        (0x111, 1) => shared.events.push_back(RawInput::ContextClick(x, y)),
        (0x112, 1) => shared.events.push_back(RawInput::PanStart(x, y)),
        (0x112, 0) => shared.events.push_back(RawInput::PanEnd),
        _ => {}
    }
}

unsafe extern "C" fn pointer_axis(
    data: *mut c_void,
    _pointer: *mut c_void,
    _time: u32,
    axis: u32,
    value: i32,
) {
    if axis != 0 {
        return;
    }
    let shared = &mut *(data as *mut Shared);
    let delta = if value > 0 { -1 } else { 1 };
    shared
        .events
        .push_back(RawInput::Wheel(shared.pointer_x, shared.pointer_y, delta));
}

unsafe extern "C" fn pointer_frame(_data: *mut c_void, _pointer: *mut c_void) {}

unsafe extern "C" fn pointer_axis_source(
    _data: *mut c_void,
    _pointer: *mut c_void,
    _axis_source: u32,
) {
}

unsafe extern "C" fn pointer_axis_stop(
    _data: *mut c_void,
    _pointer: *mut c_void,
    _time: u32,
    _axis: u32,
) {
}

unsafe extern "C" fn pointer_axis_discrete(
    _data: *mut c_void,
    _pointer: *mut c_void,
    _axis: u32,
    _discrete: i32,
) {
}

unsafe extern "C" fn keyboard_keymap(
    _data: *mut c_void,
    _keyboard: *mut c_void,
    _format: u32,
    fd: i32,
    _size: u32,
) {
    if fd >= 0 {
        close(fd);
    }
}

unsafe extern "C" fn keyboard_enter(
    _data: *mut c_void,
    _keyboard: *mut c_void,
    _serial: u32,
    _surface: *mut c_void,
    _keys: *mut c_void,
) {
}

unsafe extern "C" fn keyboard_leave(
    _data: *mut c_void,
    _keyboard: *mut c_void,
    _serial: u32,
    _surface: *mut c_void,
) {
}

unsafe extern "C" fn keyboard_key(
    data: *mut c_void,
    _keyboard: *mut c_void,
    _serial: u32,
    _time: u32,
    key: u32,
    state: u32,
) {
    if state != 1 {
        return;
    }
    let shared = &mut *(data as *mut Shared);
    if let Some(mapped) = key_from_evdev(key, shared.mods.shift) {
        shared.events.push_back(RawInput::Key(mapped, shared.mods));
    }
}

unsafe extern "C" fn keyboard_modifiers(
    data: *mut c_void,
    _keyboard: *mut c_void,
    _serial: u32,
    depressed: u32,
    _latched: u32,
    _locked: u32,
    _group: u32,
) {
    let shared = &mut *(data as *mut Shared);
    shared.mods = Modifiers {
        shift: depressed & 1 != 0,
        ctrl: depressed & 4 != 0,
        alt: depressed & 8 != 0,
    };
}

unsafe extern "C" fn keyboard_repeat_info(
    _data: *mut c_void,
    _keyboard: *mut c_void,
    _rate: i32,
    _delay: i32,
) {
}

/// libwayland stores the listener table pointer; stack arrays dangle after return.
struct WlListener<const N: usize>([*const c_void; N]);
unsafe impl<const N: usize> Sync for WlListener<N> {}

static REGISTRY_LISTENER: WlListener<2> = WlListener([
    registry_global as *const c_void,
    registry_remove as *const c_void,
]);
static SHM_LISTENER: WlListener<1> = WlListener([shm_format as *const c_void]);
static WM_BASE_LISTENER: WlListener<1> = WlListener([wm_base_ping as *const c_void]);
static SEAT_LISTENER: WlListener<2> = WlListener([
    seat_capabilities as *const c_void,
    seat_name as *const c_void,
]);
static SURFACE_LISTENER: WlListener<6> = WlListener([
    surface_enter as *const c_void,
    surface_leave as *const c_void,
    surface_preferred_scale as *const c_void,
    surface_preferred_transform as *const c_void,
    surface_preferred_scale as *const c_void,
    surface_preferred_transform as *const c_void,
]);
static XDG_SURFACE_LISTENER: WlListener<1> = WlListener([xdg_surface_configure as *const c_void]);
static TOPLEVEL_LISTENER: WlListener<2> = WlListener([
    toplevel_configure as *const c_void,
    toplevel_close as *const c_void,
]);
static POINTER_LISTENER: WlListener<9> = WlListener([
    pointer_enter as *const c_void,
    pointer_leave as *const c_void,
    pointer_motion as *const c_void,
    pointer_button as *const c_void,
    pointer_axis as *const c_void,
    pointer_frame as *const c_void,
    pointer_axis_source as *const c_void,
    pointer_axis_stop as *const c_void,
    pointer_axis_discrete as *const c_void,
]);
static KEYBOARD_LISTENER: WlListener<6> = WlListener([
    keyboard_keymap as *const c_void,
    keyboard_enter as *const c_void,
    keyboard_leave as *const c_void,
    keyboard_key as *const c_void,
    keyboard_modifiers as *const c_void,
    keyboard_repeat_info as *const c_void,
]);

fn key_from_evdev(code: u32, shift: bool) -> Option<Key> {
    Some(match code {
        1 => Key::Escape,
        59 => Key::F1,
        60 => Key::F2,
        61 => Key::F3,
        62 => Key::F4,
        63 => Key::F5,
        64 => Key::F6,
        15 => Key::Tab,
        2 => Key::Digit1,
        3 => Key::Digit2,
        14 => Key::Backspace,
        111 => Key::Delete,
        28 => Key::Enter,
        other => Key::Char(evdev_char(other, shift)?),
    })
}

fn evdev_char(code: u32, shift: bool) -> Option<char> {
    let plain = match code {
        16 => 'q',
        17 => 'w',
        18 => 'e',
        19 => 'r',
        20 => 't',
        21 => 'y',
        22 => 'u',
        23 => 'i',
        24 => 'o',
        25 => 'p',
        30 => 'a',
        31 => 's',
        32 => 'd',
        33 => 'f',
        34 => 'g',
        35 => 'h',
        36 => 'j',
        37 => 'k',
        38 => 'l',
        44 => 'z',
        45 => 'x',
        46 => 'c',
        47 => 'v',
        48 => 'b',
        49 => 'n',
        50 => 'm',
        4 => '3',
        5 => '4',
        6 => '5',
        7 => '6',
        8 => '7',
        9 => '8',
        10 => '9',
        11 => '0',
        12 => '-',
        13 => '=',
        26 => '[',
        27 => ']',
        39 => ';',
        40 => '\'',
        41 => '`',
        43 => '\\',
        51 => ',',
        52 => '.',
        53 => '/',
        57 => ' ',
        _ => return None,
    };
    Some(if shift {
        plain.to_ascii_uppercase()
    } else {
        plain
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_library_and_xdg_interfaces_are_self_consistent() {
        assert_eq!(
            unsafe { CStr::from_ptr(XDG_WM_BASE.name) }
                .to_str()
                .unwrap(),
            "xdg_wm_base"
        );
        assert_eq!(XDG_TOPLEVEL.method_count, 14);
        if Library::open().is_ok() {
            let api = Api::load().expect("wayland symbols");
            assert!(!api.wl_compositor_interface.is_null());
        }
    }
}
