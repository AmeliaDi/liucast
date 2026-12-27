use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};

use super::{render_snapshot, NATIVE_HEIGHT, NATIVE_WIDTH};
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
            Err(UiError::Unsupported("libX11.so.6 is unavailable"))
        } else {
            Ok(Self(handle))
        }
    }

    fn symbol<T: Copy>(&self, name: &std::ffi::CStr) -> Result<T, UiError> {
        // SAFETY: dlsym returns a symbol from this live library; each caller
        // requests the exact C function-pointer type declared by X11.
        let pointer = unsafe { dlsym(self.0, name.as_ptr()) };
        if pointer.is_null() {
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
    }
}

type Display = c_void;
type Window = c_ulong;
type Atom = c_ulong;
type Gc = *mut c_void;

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
    pending: unsafe extern "C" fn(*mut Display) -> c_int,
    next_event: unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int,
    flush: unsafe extern "C" fn(*mut Display) -> c_int,
    default_visual: unsafe extern "C" fn(*mut Display, c_int) -> *mut c_void,
    default_depth: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    create_gc: unsafe extern "C" fn(*mut Display, Window, c_ulong, *mut c_void) -> Gc,
    free_gc: unsafe extern "C" fn(*mut Display, Gc) -> c_int,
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

#[repr(C)]
union XEvent {
    kind: c_int,
    client: ClientMessage,
    padding: [c_long; 24],
}

pub(super) struct X11Backend {
    api: Api,
    display: *mut Display,
    window: Window,
    gc: Gc,
    image: *mut c_void,
    pixels: *mut u32,
    wm_delete: Atom,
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
            return Err(UiError::Unsupported("no X11 DISPLAY is available"));
        }
        let mut backend = Self {
            api,
            display,
            window: 0,
            gc: std::ptr::null_mut(),
            image: std::ptr::null_mut(),
            pixels: std::ptr::null_mut(),
            wm_delete: 0,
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
                NATIVE_WIDTH as c_uint,
                NATIVE_HEIGHT as c_uint,
                0,
                0,
                0x0000_8080,
            );
            if backend.window == 0 {
                return Err(UiError::Unsupported("X11 window creation failed"));
            }
            (backend.api.select_input)(display, backend.window, (1 << 0) | (1 << 15) | (1 << 17));
            let title = c"LiuCast - local studio";
            (backend.api.store_name)(display, backend.window, title.as_ptr());
            backend.wm_delete = (backend.api.intern_atom)(display, c"WM_DELETE_WINDOW".as_ptr(), 0);
            if backend.wm_delete == 0 {
                return Err(UiError::Unsupported("X11 WM_DELETE_WINDOW is unavailable"));
            }
            (backend.api.set_wm_protocols)(display, backend.window, &mut backend.wm_delete, 1);
            backend.gc = (backend.api.create_gc)(display, backend.window, 0, std::ptr::null_mut());
            if backend.gc.is_null() {
                return Err(UiError::Unsupported("X11 graphics context creation failed"));
            }
            let bytes = NATIVE_WIDTH * NATIVE_HEIGHT * std::mem::size_of::<u32>();
            let data = malloc(bytes).cast::<u32>();
            if data.is_null() {
                return Err(UiError::Unsupported("X11 framebuffer allocation failed"));
            }
            let image = (backend.api.create_image)(
                display,
                (backend.api.default_visual)(display, screen),
                (backend.api.default_depth)(display, screen) as c_uint,
                2,
                0,
                data.cast(),
                NATIVE_WIDTH as c_uint,
                NATIVE_HEIGHT as c_uint,
                32,
                0,
            );
            if image.is_null() {
                free(data.cast());
                return Err(UiError::Unsupported("X11 image creation failed"));
            }
            backend.pixels = data;
            backend.image = image;
            (backend.api.map_window)(display, backend.window);
            (backend.api.flush)(display);
        }
        Ok(backend)
    }

    pub(super) fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError> {
        // SAFETY: XEvent has the 24-long Xlib ABI size on x86_64/aarch64.
        unsafe {
            while (self.api.pending)(self.display) > 0 {
                let mut event = XEvent { padding: [0; 24] };
                (self.api.next_event)(self.display, (&mut event as *mut XEvent).cast());
                match event.kind {
                    2 | 17 => return Ok(Some(UiEvent::Quit)),
                    33 => {
                        let client = event.client;
                        if client.data.longs[0] as Atom == self.wm_delete {
                            return Ok(Some(UiEvent::Quit));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(None)
    }

    pub(super) fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        let pixels = render_snapshot(snapshot);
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
        let title = CString::new(title).unwrap_or_else(|_| c"LiuCast".to_owned());
        // SAFETY: the XImage owns a malloc allocation of exactly this size;
        // X11 copies the framebuffer during XPutImage.
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), self.pixels, pixels.len());
            (self.api.store_name)(self.display, self.window, title.as_ptr());
            (self.api.put_image)(
                self.display,
                self.window,
                self.gc,
                self.image,
                0,
                0,
                0,
                0,
                NATIVE_WIDTH as c_uint,
                NATIVE_HEIGHT as c_uint,
            );
            (self.api.flush)(self.display);
        }
        Ok(())
    }
}

impl Drop for X11Backend {
    fn drop(&mut self) {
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
    }
}
