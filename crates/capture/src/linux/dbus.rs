//! Minimal libdbus client for the xdg-desktop-portal ScreenCast API.
//!
//! Only session-bus method calls, response signals and a{sv} variants needed
//! by `CreateSession`, `SelectSources`, `Start` and `OpenPipeWireRemote` are
//! implemented. No portal runtime is shipped with the workspace; the system
//! library is loaded dynamically like VA-API.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::fd::RawFd;
use std::ptr;
use std::time::{Duration, Instant};

use super::dl::Library;
use crate::CaptureError;

const DBUS_BUS_SESSION: c_int = 0;
const DBUS_TYPE_INVALID: c_int = 0;
const DBUS_TYPE_UINT32: c_int = b'u' as c_int;
const DBUS_TYPE_INT32: c_int = b'i' as c_int;
const DBUS_TYPE_STRING: c_int = b's' as c_int;
const DBUS_TYPE_OBJECT_PATH: c_int = b'o' as c_int;
const DBUS_TYPE_UNIX_FD: c_int = b'h' as c_int;
const DBUS_TYPE_ARRAY: c_int = b'a' as c_int;
const DBUS_TYPE_VARIANT: c_int = b'v' as c_int;
const DBUS_TYPE_STRUCT: c_int = b'r' as c_int;
const DBUS_TYPE_DICT_ENTRY: c_int = b'e' as c_int;
const DBUS_MESSAGE_TYPE_METHOD_RETURN: c_int = 2;
const DBUS_MESSAGE_TYPE_SIGNAL: c_int = 4;
const PORTAL_BUS_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST_INTERFACE: &str = "org.freedesktop.portal.Request";
const SCREENCAST_INTERFACE: &str = "org.freedesktop.portal.ScreenCast";
const PORTAL_TIMEOUT_MS: c_int = 60_000;

extern "C" {
    fn dup(fd: c_int) -> c_int;
}

#[repr(C)]
struct DbusError {
    name: *const c_char,
    message: *const c_char,
    dummy: u32,
    _pad: u32,
    padding1: *mut c_void,
}

impl DbusError {
    fn new() -> Self {
        Self {
            name: ptr::null(),
            message: ptr::null(),
            dummy: 0,
            _pad: 0,
            padding1: ptr::null_mut(),
        }
    }
}

// 64-bit layout of libdbus' DBusMessageIter (72 bytes, pointer aligned).
#[repr(C)]
struct DbusMessageIter {
    _dummy: [u64; 9],
}

impl DbusMessageIter {
    fn zeroed() -> Self {
        Self { _dummy: [0; 9] }
    }
}

type BusGetPrivate = unsafe extern "C" fn(c_int, *mut DbusError) -> *mut c_void;
type ConnectionClose = unsafe extern "C" fn(*mut c_void) -> c_int;
type ConnectionUnref = unsafe extern "C" fn(*mut c_void);
type ConnectionPopMessage = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type ConnectionReadWrite = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ConnectionSendWithReply =
    unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, *mut DbusError) -> *mut c_void;
type BusAddMatch = unsafe extern "C" fn(*mut c_void, *const c_char, *mut DbusError);
type BusGetUniqueName = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type ErrorInit = unsafe extern "C" fn(*mut DbusError);
type ErrorFree = unsafe extern "C" fn(*mut DbusError);
type ErrorIsSet = unsafe extern "C" fn(*const DbusError) -> c_int;
type MessageNewMethodCall =
    unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, *const c_char) -> *mut c_void;
type MessageUnref = unsafe extern "C" fn(*mut c_void);
type MessageGetType = unsafe extern "C" fn(*mut c_void) -> c_int;
type MessageGetPath = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type MessageIsSignal = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type MessageIterInitAppend = unsafe extern "C" fn(*mut c_void, *mut DbusMessageIter);
type MessageIterInit = unsafe extern "C" fn(*mut c_void, *mut DbusMessageIter) -> c_int;
type MessageIterAppendBasic =
    unsafe extern "C" fn(*mut DbusMessageIter, c_int, *const c_void) -> c_int;
type MessageIterOpenContainer =
    unsafe extern "C" fn(*mut DbusMessageIter, c_int, *const c_char, *mut DbusMessageIter) -> c_int;
type MessageIterCloseContainer =
    unsafe extern "C" fn(*mut DbusMessageIter, *mut DbusMessageIter) -> c_int;
type MessageIterGetArgType = unsafe extern "C" fn(*mut DbusMessageIter) -> c_int;
type MessageIterRecurse = unsafe extern "C" fn(*mut DbusMessageIter, *mut DbusMessageIter);
type MessageIterGetBasic = unsafe extern "C" fn(*mut DbusMessageIter, *mut c_void);
type MessageIterNext = unsafe extern "C" fn(*mut DbusMessageIter) -> c_int;

struct DbusApi {
    _lib: Library,
    bus_get_private: BusGetPrivate,
    connection_close: ConnectionClose,
    connection_unref: ConnectionUnref,
    connection_pop_message: ConnectionPopMessage,
    connection_read_write: ConnectionReadWrite,
    connection_send_with_reply: ConnectionSendWithReply,
    bus_add_match: BusAddMatch,
    bus_get_unique_name: BusGetUniqueName,
    error_init: ErrorInit,
    error_free: ErrorFree,
    error_is_set: ErrorIsSet,
    message_new_method_call: MessageNewMethodCall,
    message_unref: MessageUnref,
    message_get_type: MessageGetType,
    message_get_path: MessageGetPath,
    message_is_signal: MessageIsSignal,
    message_iter_init_append: MessageIterInitAppend,
    message_iter_init: MessageIterInit,
    message_iter_append_basic: MessageIterAppendBasic,
    message_iter_open_container: MessageIterOpenContainer,
    message_iter_close_container: MessageIterCloseContainer,
    message_iter_get_arg_type: MessageIterGetArgType,
    message_iter_recurse: MessageIterRecurse,
    message_iter_get_basic: MessageIterGetBasic,
    message_iter_next: MessageIterNext,
}

impl DbusApi {
    fn load() -> Result<Self, String> {
        let lib = Library::open("libdbus-1.so.3")?;
        // SAFETY: every symbol is resolved from the live libdbus handle and
        // the requested types match the installed libdbus 1.x C ABI.
        let api = Self {
            bus_get_private: unsafe { lib.symbol("dbus_bus_get_private")? },
            connection_close: unsafe { lib.symbol("dbus_connection_close")? },
            connection_unref: unsafe { lib.symbol("dbus_connection_unref")? },
            connection_pop_message: unsafe { lib.symbol("dbus_connection_pop_message")? },
            connection_read_write: unsafe { lib.symbol("dbus_connection_read_write")? },
            connection_send_with_reply: unsafe {
                lib.symbol("dbus_connection_send_with_reply_and_block")?
            },
            bus_add_match: unsafe { lib.symbol("dbus_bus_add_match")? },
            bus_get_unique_name: unsafe { lib.symbol("dbus_bus_get_unique_name")? },
            error_init: unsafe { lib.symbol("dbus_error_init")? },
            error_free: unsafe { lib.symbol("dbus_error_free")? },
            error_is_set: unsafe { lib.symbol("dbus_error_is_set")? },
            message_new_method_call: unsafe { lib.symbol("dbus_message_new_method_call")? },
            message_unref: unsafe { lib.symbol("dbus_message_unref")? },
            message_get_type: unsafe { lib.symbol("dbus_message_get_type")? },
            message_get_path: unsafe { lib.symbol("dbus_message_get_path")? },
            message_is_signal: unsafe { lib.symbol("dbus_message_is_signal")? },
            message_iter_init_append: unsafe { lib.symbol("dbus_message_iter_init_append")? },
            message_iter_init: unsafe { lib.symbol("dbus_message_iter_init")? },
            message_iter_append_basic: unsafe { lib.symbol("dbus_message_iter_append_basic")? },
            message_iter_open_container: unsafe { lib.symbol("dbus_message_iter_open_container")? },
            message_iter_close_container: unsafe {
                lib.symbol("dbus_message_iter_close_container")?
            },
            message_iter_get_arg_type: unsafe { lib.symbol("dbus_message_iter_get_arg_type")? },
            message_iter_recurse: unsafe { lib.symbol("dbus_message_iter_recurse")? },
            message_iter_get_basic: unsafe { lib.symbol("dbus_message_iter_get_basic")? },
            message_iter_next: unsafe { lib.symbol("dbus_message_iter_next")? },
            _lib: lib,
        };
        Ok(api)
    }

    fn error_message(&self, error: &mut DbusError, context: &str) -> String {
        // SAFETY: `error` was initialized by error_init.
        if unsafe { (self.error_is_set)(error) } == 0 {
            return context.to_string();
        }
        let name = if error.name.is_null() {
            "unknown".to_string()
        } else {
            // SAFETY: libdbus returns NUL-terminated strings.
            unsafe { CStr::from_ptr(error.name) }
                .to_string_lossy()
                .into_owned()
        };
        let message = if error.message.is_null() {
            String::new()
        } else {
            // SAFETY: libdbus returns NUL-terminated strings.
            unsafe { CStr::from_ptr(error.message) }
                .to_string_lossy()
                .into_owned()
        };
        let text = if message.is_empty() {
            format!("{context}: {name}")
        } else {
            format!("{context}: {name}: {message}")
        };
        // SAFETY: error was initialized and is freed exactly once here.
        unsafe { (self.error_free)(error) };
        text
    }
}

pub(crate) struct DbusConnection {
    api: DbusApi,
    conn: *mut c_void,
}

// SAFETY: the connection is exclusively owned by this wrapper and only used
// sequentially (portal setup on the opening thread, close after the capture
// thread has stopped). libdbus serializes the private connection internally.
unsafe impl Send for DbusConnection {}

impl DbusConnection {
    pub(crate) fn connect_session() -> Result<Self, CaptureError> {
        let api = DbusApi::load().map_err(|error| {
            liucast_log::warn!("capture::dbus", "libdbus load failed: {error}");
            CaptureError::Backend(error)
        })?;
        let mut error = DbusError::new();
        // SAFETY: error is writable, bus type is valid.
        unsafe { (api.error_init)(&mut error) };
        // SAFETY: error was initialized; libdbus copies/owns returned strings.
        let conn = unsafe { (api.bus_get_private)(DBUS_BUS_SESSION, &mut error) };
        if conn.is_null() {
            let message = api.error_message(&mut error, "dbus_bus_get_private(SESSION)");
            liucast_log::warn!("capture::dbus", "session bus connect failed: {message}");
            return Err(CaptureError::Backend(message));
        }
        // SAFETY: error was initialized; clearing is safe even if unset.
        unsafe { (api.error_free)(&mut error) };
        liucast_log::debug!("capture::dbus", "session bus connected");
        Ok(Self { api, conn })
    }

    fn unique_name(&self) -> Result<String, CaptureError> {
        // SAFETY: the connection is live; returns a NUL-terminated string or null.
        let raw = unsafe { (self.api.bus_get_unique_name)(self.conn) };
        if raw.is_null() {
            return Err(CaptureError::Backend(
                "dbus_bus_get_unique_name returned null".into(),
            ));
        }
        // SAFETY: checked non-null above.
        Ok(unsafe { CStr::from_ptr(raw) }
            .to_string_lossy()
            .into_owned())
    }

    fn add_match(&self, rule: &str) -> Result<(), CaptureError> {
        let rule =
            CString::new(rule).map_err(|_| CaptureError::Backend("NUL in match rule".into()))?;
        let mut error = DbusError::new();
        // SAFETY: error is writable.
        unsafe { (self.api.error_init)(&mut error) };
        // SAFETY: connection live, rule NUL-terminated.
        unsafe { (self.api.bus_add_match)(self.conn, rule.as_ptr(), &mut error) };
        // SAFETY: error was initialized.
        if unsafe { (self.api.error_is_set)(&error) } != 0 {
            let message = self.api.error_message(&mut error, "dbus_bus_add_match");
            return Err(CaptureError::Backend(message));
        }
        // SAFETY: initialized, must be freed.
        unsafe { (self.api.error_free)(&mut error) };
        Ok(())
    }

    fn new_method_call(&self, interface: &str, method: &str) -> Result<*mut c_void, CaptureError> {
        let dest = CString::new(PORTAL_BUS_NAME).expect("static bus name");
        let path = CString::new(PORTAL_PATH).expect("static path");
        let interface = CString::new(interface)
            .map_err(|_| CaptureError::Backend("NUL in interface".into()))?;
        let method =
            CString::new(method).map_err(|_| CaptureError::Backend("NUL in method".into()))?;
        // SAFETY: all strings are NUL-terminated and live for the call.
        let message = unsafe {
            (self.api.message_new_method_call)(
                dest.as_ptr(),
                path.as_ptr(),
                interface.as_ptr(),
                method.as_ptr(),
            )
        };
        if message.is_null() {
            return Err(CaptureError::Backend(
                "dbus_message_new_method_call returned null".into(),
            ));
        }
        Ok(message)
    }

    fn release_message(&self, message: *mut c_void) {
        if !message.is_null() {
            // SAFETY: message was allocated by libdbus and is owned here.
            unsafe { (self.api.message_unref)(message) };
        }
    }

    fn send_with_reply(
        &self,
        message: *mut c_void,
        timeout_ms: c_int,
    ) -> Result<*mut c_void, CaptureError> {
        let mut error = DbusError::new();
        // SAFETY: error is writable.
        unsafe { (self.api.error_init)(&mut error) };
        // SAFETY: connection and message are live.
        let reply = unsafe {
            (self.api.connection_send_with_reply)(self.conn, message, timeout_ms, &mut error)
        };
        if reply.is_null() {
            let message = self
                .api
                .error_message(&mut error, "dbus_connection_send_with_reply_and_block");
            return Err(CaptureError::Backend(message));
        }
        // SAFETY: error was initialized.
        unsafe { (self.api.error_free)(&mut error) };
        Ok(reply)
    }

    fn wait_response(
        &self,
        request_path: &str,
        timeout_ms: c_int,
    ) -> Result<PortalResults, CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
        let expected_path = CString::new(request_path)
            .map_err(|_| CaptureError::Backend("NUL in request path".into()))?;
        let request_iface = CString::new(REQUEST_INTERFACE).expect("static interface");
        let response_member = CString::new("Response").expect("static member");
        loop {
            loop {
                // SAFETY: connection is live; returned message is owned by us.
                let message = unsafe { (self.api.connection_pop_message)(self.conn) };
                if message.is_null() {
                    break;
                }
                if self.message_matches_response(
                    message,
                    expected_path.as_ptr(),
                    request_iface.as_ptr(),
                    response_member.as_ptr(),
                ) {
                    let parsed = self.parse_response(message);
                    self.release_message(message);
                    return parsed;
                }
                self.release_message(message);
            }
            let now = Instant::now();
            if now >= deadline {
                liucast_log::warn!(
                    "capture::dbus",
                    "portal Response timed out after {timeout_ms}ms on {request_path}"
                );
                return Err(CaptureError::Backend(format!(
                    "timed out waiting for portal Response on {request_path}"
                )));
            }
            let remaining = deadline.duration_since(now);
            let wait_ms = remaining.as_millis().min(100) as c_int;
            // SAFETY: connection is live; read/write only pumps libdbus.
            let ok = unsafe { (self.api.connection_read_write)(self.conn, wait_ms) };
            if ok == 0 {
                return Err(CaptureError::Backend(
                    "D-Bus connection closed while waiting for portal Response".into(),
                ));
            }
        }
    }

    fn message_matches_response(
        &self,
        message: *mut c_void,
        expected_path: *const c_char,
        request_iface: *const c_char,
        member: *const c_char,
    ) -> bool {
        // SAFETY: message is a live DBusMessage.
        let message_type = unsafe { (self.api.message_get_type)(message) };
        if message_type != DBUS_MESSAGE_TYPE_SIGNAL {
            return false;
        }
        // SAFETY: message live; strings checked against static values.
        if unsafe { (self.api.message_is_signal)(message, request_iface, member) } == 0 {
            return false;
        }
        // SAFETY: returns null or a NUL-terminated path owned by message.
        let path = unsafe { (self.api.message_get_path)(message) };
        if path.is_null() {
            return false;
        }
        // SAFETY: both pointers are valid NUL-terminated C strings.
        unsafe { CStr::from_ptr(path) == CStr::from_ptr(expected_path) }
    }

    fn parse_response(&self, message: *mut c_void) -> Result<PortalResults, CaptureError> {
        let mut iter = DbusMessageIter::zeroed();
        // SAFETY: message and iter are valid.
        if unsafe { (self.api.message_iter_init)(message, &mut iter) } == 0 {
            return Err(CaptureError::Backend("portal Response has no body".into()));
        }
        // SAFETY: iterator is initialized.
        if unsafe { (self.api.message_iter_get_arg_type)(&mut iter) } != DBUS_TYPE_UINT32 {
            return Err(CaptureError::Backend(
                "portal Response first argument is not uint32".into(),
            ));
        }
        let mut code = 0_u32;
        // SAFETY: valid iterator of type uint32 and writable output.
        unsafe { (self.api.message_iter_get_basic)(&mut iter, (&mut code as *mut u32).cast()) };
        if code != 0 {
            return Err(CaptureError::Backend(format!(
                "portal request was cancelled or failed (response {code})"
            )));
        }
        // SAFETY: iterator currently at uint32.
        if unsafe { (self.api.message_iter_next)(&mut iter) } == 0 {
            return Err(CaptureError::Backend(
                "portal Response is missing results dictionary".into(),
            ));
        }
        let mut results = PortalResults::default();
        self.parse_results_dict(&mut iter, &mut results)?;
        Ok(results)
    }

    fn parse_results_dict(
        &self,
        iter: &mut DbusMessageIter,
        results: &mut PortalResults,
    ) -> Result<(), CaptureError> {
        // SAFETY: iterator points to an array of dict entries.
        if unsafe { (self.api.message_iter_get_arg_type)(iter) } != DBUS_TYPE_ARRAY {
            return Err(CaptureError::Backend(
                "portal results is not an a{{sv}} array".into(),
            ));
        }
        let mut array = DbusMessageIter::zeroed();
        // SAFETY: recursing into a valid array container.
        unsafe { (self.api.message_iter_recurse)(iter, &mut array) };
        loop {
            // SAFETY: iterator valid.
            let arg_type = unsafe { (self.api.message_iter_get_arg_type)(&mut array) };
            if arg_type == DBUS_TYPE_INVALID {
                break;
            }
            if arg_type != DBUS_TYPE_DICT_ENTRY {
                return Err(CaptureError::Backend(
                    "portal results contains a non-dict entry".into(),
                ));
            }
            let mut entry = DbusMessageIter::zeroed();
            // SAFETY: recursing into dict entry.
            unsafe { (self.api.message_iter_recurse)(&mut array, &mut entry) };
            let key = self.iter_string(&mut entry)?;
            // SAFETY: valid dict entry iterator.
            if unsafe { (self.api.message_iter_next)(&mut entry) } == 0 {
                return Err(CaptureError::Backend(
                    "portal dict entry is missing variant value".into(),
                ));
            }
            // SAFETY: valid iterator.
            if unsafe { (self.api.message_iter_get_arg_type)(&mut entry) } != DBUS_TYPE_VARIANT {
                return Err(CaptureError::Backend(
                    "portal dict entry value is not a variant".into(),
                ));
            }
            let mut variant = DbusMessageIter::zeroed();
            // SAFETY: recursing into variant.
            unsafe { (self.api.message_iter_recurse)(&mut entry, &mut variant) };
            match key.as_str() {
                "session_handle" => results.session_handle = Some(self.iter_string(&mut variant)?),
                "restore_token" => results.restore_token = Some(self.iter_string(&mut variant)?),
                "streams" => self.parse_streams(&mut variant, results)?,
                _ => {}
            }
            // SAFETY: advance array iterator.
            if unsafe { (self.api.message_iter_next)(&mut array) } == 0 {
                break;
            }
        }
        Ok(())
    }

    fn parse_streams(
        &self,
        iter: &mut DbusMessageIter,
        results: &mut PortalResults,
    ) -> Result<(), CaptureError> {
        // SAFETY: iterator points to array of (u a{sv}) structs.
        if unsafe { (self.api.message_iter_get_arg_type)(iter) } != DBUS_TYPE_ARRAY {
            return Err(CaptureError::Backend(
                "portal streams is not an array".into(),
            ));
        }
        let mut array = DbusMessageIter::zeroed();
        // SAFETY: recurse into valid array.
        unsafe { (self.api.message_iter_recurse)(iter, &mut array) };
        loop {
            // SAFETY: iterator valid.
            if unsafe { (self.api.message_iter_get_arg_type)(&mut array) } == DBUS_TYPE_INVALID {
                break;
            }
            let mut structure = DbusMessageIter::zeroed();
            // SAFETY: recurse into struct element.
            unsafe { (self.api.message_iter_recurse)(&mut array, &mut structure) };
            // SAFETY: valid struct iterator.
            if unsafe { (self.api.message_iter_get_arg_type)(&mut structure) } != DBUS_TYPE_UINT32 {
                return Err(CaptureError::Backend(
                    "portal stream node id is not uint32".into(),
                ));
            }
            let mut node_id = 0_u32;
            // SAFETY: uint32 iterator and writable value.
            unsafe {
                (self.api.message_iter_get_basic)(&mut structure, (&mut node_id as *mut u32).cast())
            };
            // SAFETY: advance to properties dict.
            if unsafe { (self.api.message_iter_next)(&mut structure) } == 0 {
                return Err(CaptureError::Backend(
                    "portal stream entry is missing properties".into(),
                ));
            }
            let mut stream = PortalStream {
                node_id,
                width: 0,
                height: 0,
                mapping_id: String::new(),
                source_type: 0,
            };
            self.parse_stream_props(&mut structure, &mut stream)?;
            results.streams.push(stream);
            // SAFETY: advance array iterator.
            if unsafe { (self.api.message_iter_next)(&mut array) } == 0 {
                break;
            }
        }
        Ok(())
    }

    fn parse_stream_props(
        &self,
        iter: &mut DbusMessageIter,
        stream: &mut PortalStream,
    ) -> Result<(), CaptureError> {
        // SAFETY: iterator points to a{sv}.
        if unsafe { (self.api.message_iter_get_arg_type)(iter) } != DBUS_TYPE_ARRAY {
            return Err(CaptureError::Backend(
                "portal stream properties is not an array".into(),
            ));
        }
        let mut array = DbusMessageIter::zeroed();
        // SAFETY: recurse into valid array.
        unsafe { (self.api.message_iter_recurse)(iter, &mut array) };
        loop {
            // SAFETY: iterator valid.
            if unsafe { (self.api.message_iter_get_arg_type)(&mut array) } == DBUS_TYPE_INVALID {
                break;
            }
            let mut entry = DbusMessageIter::zeroed();
            // SAFETY: recurse into dict entry.
            unsafe { (self.api.message_iter_recurse)(&mut array, &mut entry) };
            let key = self.iter_string(&mut entry)?;
            // SAFETY: advance to variant.
            if unsafe { (self.api.message_iter_next)(&mut entry) } == 0 {
                return Err(CaptureError::Backend(
                    "portal stream property is missing value".into(),
                ));
            }
            let mut variant = DbusMessageIter::zeroed();
            // SAFETY: recurse into variant.
            unsafe { (self.api.message_iter_recurse)(&mut entry, &mut variant) };
            match key.as_str() {
                "mapping_id" => stream.mapping_id = self.iter_string(&mut variant)?,
                "source_type" => stream.source_type = self.iter_u32(&mut variant)?,
                "size" => {
                    let (width, height) = self.iter_size(&mut variant)?;
                    stream.width = width;
                    stream.height = height;
                }
                _ => {}
            }
            // SAFETY: advance array iterator.
            if unsafe { (self.api.message_iter_next)(&mut array) } == 0 {
                break;
            }
        }
        Ok(())
    }

    fn iter_string(&self, iter: &mut DbusMessageIter) -> Result<String, CaptureError> {
        // SAFETY: iterator is valid; arg type query is safe.
        let arg_type = unsafe { (self.api.message_iter_get_arg_type)(iter) };
        if arg_type != DBUS_TYPE_STRING && arg_type != DBUS_TYPE_OBJECT_PATH {
            return Err(CaptureError::Backend(
                "portal string/object path has unexpected type".into(),
            ));
        }
        let mut raw: *const c_char = ptr::null();
        // SAFETY: D-Bus returns a pointer into the message for s/o.
        unsafe {
            (self.api.message_iter_get_basic)(
                iter,
                (&mut raw as *mut *const c_char).cast::<c_void>(),
            )
        };
        if raw.is_null() {
            return Err(CaptureError::Backend("portal string is null".into()));
        }
        // SAFETY: checked non-null; message alive during call.
        Ok(unsafe { CStr::from_ptr(raw) }
            .to_string_lossy()
            .into_owned())
    }

    fn iter_u32(&self, iter: &mut DbusMessageIter) -> Result<u32, CaptureError> {
        // SAFETY: iterator valid.
        let arg_type = unsafe { (self.api.message_iter_get_arg_type)(iter) };
        if arg_type != DBUS_TYPE_UINT32 {
            return Err(CaptureError::Backend(
                "portal uint32 has unexpected type".into(),
            ));
        }
        let mut value = 0_u32;
        // SAFETY: valid iterator of type uint32.
        unsafe { (self.api.message_iter_get_basic)(iter, (&mut value as *mut u32).cast()) };
        Ok(value)
    }

    fn iter_size(&self, iter: &mut DbusMessageIter) -> Result<(u32, u32), CaptureError> {
        // SAFETY: iterator valid.
        if unsafe { (self.api.message_iter_get_arg_type)(iter) } != DBUS_TYPE_STRUCT {
            return Err(CaptureError::Backend("portal size is not a struct".into()));
        }
        let mut structure = DbusMessageIter::zeroed();
        // SAFETY: recurse into struct.
        unsafe { (self.api.message_iter_recurse)(iter, &mut structure) };
        let width = self.iter_i32_as_u32(&mut structure)?;
        // SAFETY: advance to second int.
        if unsafe { (self.api.message_iter_next)(&mut structure) } == 0 {
            return Err(CaptureError::Backend(
                "portal size struct is missing height".into(),
            ));
        }
        let height = self.iter_i32_as_u32(&mut structure)?;
        Ok((width, height))
    }

    fn iter_i32_as_u32(&self, iter: &mut DbusMessageIter) -> Result<u32, CaptureError> {
        // SAFETY: iterator valid.
        let arg_type = unsafe { (self.api.message_iter_get_arg_type)(iter) };
        if arg_type != DBUS_TYPE_INT32 && arg_type != DBUS_TYPE_UINT32 {
            return Err(CaptureError::Backend(
                "portal size field has unexpected type".into(),
            ));
        }
        let mut value = 0_i32;
        // SAFETY: both i32 and u32 are 4-byte values; reading into i32 handles
        // positive dimensions returned as either type on little-endian hosts.
        unsafe { (self.api.message_iter_get_basic)(iter, (&mut value as *mut i32).cast()) };
        if value <= 0 {
            return Err(CaptureError::Backend(format!(
                "portal returned invalid size component {value}"
            )));
        }
        Ok(value as u32)
    }

    fn append_basic(
        &self,
        iter: &mut DbusMessageIter,
        arg_type: c_int,
        value: *const c_void,
    ) -> Result<(), CaptureError> {
        // SAFETY: iter is a live append iterator and value type matches arg_type.
        if unsafe { (self.api.message_iter_append_basic)(iter, arg_type, value) } == 0 {
            return Err(CaptureError::Backend(
                "dbus_message_iter_append_basic failed".into(),
            ));
        }
        Ok(())
    }

    fn open_container(
        &self,
        iter: &mut DbusMessageIter,
        arg_type: c_int,
        signature: Option<&str>,
    ) -> Result<DbusMessageIter, CaptureError> {
        let signature = signature
            .map(CString::new)
            .transpose()
            .map_err(|_| CaptureError::Backend("NUL in container signature".into()))?;
        let mut child = DbusMessageIter::zeroed();
        // SAFETY: iter live; signature pointer valid for the call or null.
        let result = unsafe {
            (self.api.message_iter_open_container)(
                iter,
                arg_type,
                signature
                    .as_ref()
                    .map_or(ptr::null(), |value| value.as_ptr()),
                &mut child,
            )
        };
        if result == 0 {
            return Err(CaptureError::Backend(
                "dbus_message_iter_open_container failed".into(),
            ));
        }
        Ok(child)
    }

    fn close_container(
        &self,
        iter: &mut DbusMessageIter,
        child: &mut DbusMessageIter,
    ) -> Result<(), CaptureError> {
        // SAFETY: child was opened from iter and not closed yet.
        if unsafe { (self.api.message_iter_close_container)(iter, child) } == 0 {
            return Err(CaptureError::Backend(
                "dbus_message_iter_close_container failed".into(),
            ));
        }
        Ok(())
    }

    fn init_append(&self, message: *mut c_void) -> DbusMessageIter {
        let mut iter = DbusMessageIter::zeroed();
        // SAFETY: message is a live method call.
        unsafe { (self.api.message_iter_init_append)(message, &mut iter) };
        iter
    }

    fn append_string(
        &self,
        iter: &mut DbusMessageIter,
        arg_type: c_int,
        value: &str,
    ) -> Result<(), CaptureError> {
        let value =
            CString::new(value).map_err(|_| CaptureError::Backend("NUL in D-Bus string".into()))?;
        let ptr = value.as_ptr();
        self.append_basic(iter, arg_type, (&ptr as *const *const c_char).cast())
    }

    fn append_u32(&self, iter: &mut DbusMessageIter, value: u32) -> Result<(), CaptureError> {
        self.append_basic(iter, DBUS_TYPE_UINT32, (&value as *const u32).cast())
    }

    fn append_dict_string(
        &self,
        array: &mut DbusMessageIter,
        key: &str,
        value: &str,
    ) -> Result<(), CaptureError> {
        let mut entry = self.open_container(array, DBUS_TYPE_DICT_ENTRY, None)?;
        self.append_string(&mut entry, DBUS_TYPE_STRING, key)?;
        let mut variant = self.open_container(&mut entry, DBUS_TYPE_VARIANT, Some("s"))?;
        self.append_string(&mut variant, DBUS_TYPE_STRING, value)?;
        self.close_container(&mut entry, &mut variant)?;
        self.close_container(array, &mut entry)
    }

    fn append_dict_u32(
        &self,
        array: &mut DbusMessageIter,
        key: &str,
        value: u32,
    ) -> Result<(), CaptureError> {
        let mut entry = self.open_container(array, DBUS_TYPE_DICT_ENTRY, None)?;
        self.append_string(&mut entry, DBUS_TYPE_STRING, key)?;
        let mut variant = self.open_container(&mut entry, DBUS_TYPE_VARIANT, Some("u"))?;
        self.append_u32(&mut variant, value)?;
        self.close_container(&mut entry, &mut variant)?;
        self.close_container(array, &mut entry)
    }

    fn request_path(&self, handle_token: &str) -> Result<String, CaptureError> {
        let unique = self.unique_name()?;
        let unique = unique.trim_start_matches(':').replace('.', "_");
        Ok(format!(
            "/org/freedesktop/portal/desktop/request/{unique}/{handle_token}"
        ))
    }

    fn call_portal_request(
        &self,
        interface: &str,
        method: &str,
        handle_token: &str,
        append_args: impl FnOnce(&Self, &mut DbusMessageIter) -> Result<(), CaptureError>,
    ) -> Result<PortalResults, CaptureError> {
        let request_path = self.request_path(handle_token)?;
        liucast_log::debug!(
            "capture::dbus",
            "portal call {interface}.{method} handle_token={handle_token}"
        );
        let match_rule = format!(
            "type='signal',sender='{PORTAL_BUS_NAME}',interface='{REQUEST_INTERFACE}',member='Response',path='{request_path}'"
        );
        self.add_match(&match_rule)?;
        let message = self.new_method_call(interface, method)?;
        let mut iter = self.init_append(message);
        if let Err(error) = append_args(self, &mut iter) {
            self.release_message(message);
            return Err(error);
        }
        let reply = self.send_with_reply(message, PORTAL_TIMEOUT_MS);
        self.release_message(message);
        let reply = reply?;
        // Validate reply is a method return and parse the request handle for
        // diagnostics; the portal guarantees the predicted path.
        // SAFETY: reply is a live message returned by libdbus.
        let reply_type = unsafe { (self.api.message_get_type)(reply) };
        if reply_type != DBUS_MESSAGE_TYPE_METHOD_RETURN {
            self.release_message(reply);
            return Err(CaptureError::Backend(format!(
                "portal method {interface}.{method} did not return a method response"
            )));
        }
        let reply_path = {
            let mut reply_iter = DbusMessageIter::zeroed();
            // SAFETY: reply live.
            if unsafe { (self.api.message_iter_init)(reply, &mut reply_iter) } != 0
                && unsafe { (self.api.message_iter_get_arg_type)(&mut reply_iter) }
                    == DBUS_TYPE_OBJECT_PATH
            {
                self.iter_string(&mut reply_iter).ok()
            } else {
                None
            }
        };
        self.release_message(reply);
        if let Some(path) = &reply_path {
            if path != &request_path {
                // Portal implementations may use a different request path if
                // our unique-name prediction was raced; listen there as well.
                let rule = format!(
                    "type='signal',sender='{PORTAL_BUS_NAME}',interface='{REQUEST_INTERFACE}',member='Response',path='{path}'"
                );
                self.add_match(&rule)?;
                return self.wait_response(path, PORTAL_TIMEOUT_MS);
            }
        }
        self.wait_response(&request_path, PORTAL_TIMEOUT_MS)
    }

    pub(crate) fn create_session(
        &self,
        handle_token: &str,
        session_token: &str,
    ) -> Result<PortalResults, CaptureError> {
        self.call_portal_request(
            SCREENCAST_INTERFACE,
            "CreateSession",
            handle_token,
            |conn, iter| {
                let mut options = conn.open_container(iter, DBUS_TYPE_ARRAY, Some("{sv}"))?;
                conn.append_dict_string(&mut options, "handle_token", handle_token)?;
                conn.append_dict_string(&mut options, "session_handle_token", session_token)?;
                conn.close_container(iter, &mut options)
            },
        )
    }

    pub(crate) fn select_sources(
        &self,
        session: &str,
        handle_token: &str,
        restore_token: Option<&str>,
    ) -> Result<PortalResults, CaptureError> {
        self.call_portal_request(
            SCREENCAST_INTERFACE,
            "SelectSources",
            handle_token,
            |conn, iter| {
                conn.append_string(iter, DBUS_TYPE_OBJECT_PATH, session)?;
                let mut options = conn.open_container(iter, DBUS_TYPE_ARRAY, Some("{sv}"))?;
                conn.append_dict_string(&mut options, "handle_token", handle_token)?;
                // Monitor (1) and window (2) sources; virtual (4) is optional.
                conn.append_dict_u32(&mut options, "types", 1 | 2)?;
                conn.append_dict_u32(&mut options, "cursor_mode", 1)?;
                conn.append_dict_u32(&mut options, "persist_mode", 2)?;
                if let Some(token) = restore_token {
                    conn.append_dict_string(&mut options, "restore_token", token)?;
                }
                conn.close_container(iter, &mut options)
            },
        )
    }

    pub(crate) fn start(
        &self,
        session: &str,
        handle_token: &str,
    ) -> Result<PortalResults, CaptureError> {
        self.call_portal_request(SCREENCAST_INTERFACE, "Start", handle_token, |conn, iter| {
            conn.append_string(iter, DBUS_TYPE_OBJECT_PATH, session)?;
            conn.append_string(iter, DBUS_TYPE_STRING, "")?;
            let mut options = conn.open_container(iter, DBUS_TYPE_ARRAY, Some("{sv}"))?;
            conn.append_dict_string(&mut options, "handle_token", handle_token)?;
            conn.close_container(iter, &mut options)
        })
    }

    pub(crate) fn open_pipewire_remote(&self, session: &str) -> Result<RawFd, CaptureError> {
        let message = self.new_method_call(SCREENCAST_INTERFACE, "OpenPipeWireRemote")?;
        let mut iter = self.init_append(message);
        let append_result = (|| {
            self.append_string(&mut iter, DBUS_TYPE_OBJECT_PATH, session)?;
            let mut options = self.open_container(&mut iter, DBUS_TYPE_ARRAY, Some("{sv}"))?;
            self.close_container(&mut iter, &mut options)
        })();
        if let Err(error) = append_result {
            self.release_message(message);
            return Err(error);
        }
        let reply = self.send_with_reply(message, PORTAL_TIMEOUT_MS);
        self.release_message(message);
        let reply = reply?;
        // SAFETY: reply is a live message.
        let reply_type = unsafe { (self.api.message_get_type)(reply) };
        if reply_type != DBUS_MESSAGE_TYPE_METHOD_RETURN {
            self.release_message(reply);
            return Err(CaptureError::Backend(
                "OpenPipeWireRemote did not return a method response".into(),
            ));
        }
        let mut reply_iter = DbusMessageIter::zeroed();
        // SAFETY: reply live.
        if unsafe { (self.api.message_iter_init)(reply, &mut reply_iter) } == 0 {
            self.release_message(reply);
            return Err(CaptureError::Backend(
                "OpenPipeWireRemote reply has no body".into(),
            ));
        }
        // SAFETY: iterator initialized.
        if unsafe { (self.api.message_iter_get_arg_type)(&mut reply_iter) } != DBUS_TYPE_UNIX_FD {
            self.release_message(reply);
            return Err(CaptureError::Backend(
                "OpenPipeWireRemote did not return a unix fd".into(),
            ));
        }
        let mut fd = -1_i32;
        // SAFETY: libdbus returns the unix fd for a DBUS_TYPE_UNIX_FD basic.
        unsafe { (self.api.message_iter_get_basic)(&mut reply_iter, (&mut fd as *mut i32).cast()) };
        self.release_message(reply);
        if fd < 0 {
            return Err(CaptureError::Backend(
                "OpenPipeWireRemote returned an invalid fd".into(),
            ));
        }
        // The message may own the fd until unref; duplicate it so PipeWire
        // receives an independent descriptor.
        // SAFETY: dup on a valid returned descriptor.
        let duplicated = unsafe { dup(fd) };
        if duplicated < 0 {
            return Err(CaptureError::Backend(
                "dup on portal PipeWire fd failed".into(),
            ));
        }
        Ok(duplicated)
    }
}

impl Drop for DbusConnection {
    fn drop(&mut self) {
        if !self.conn.is_null() {
            // SAFETY: private connection was created by dbus_bus_get_private.
            unsafe {
                (self.api.connection_close)(self.conn);
                (self.api.connection_unref)(self.conn);
            }
            self.conn = ptr::null_mut();
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PortalStream {
    pub node_id: u32,
    pub width: u32,
    pub height: u32,
    pub mapping_id: String,
    pub source_type: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PortalResults {
    pub session_handle: Option<String>,
    pub restore_token: Option<String>,
    pub streams: Vec<PortalStream>,
}

fn restore_token_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("liucast").join("portal-restore-token"))
}

/// Owns the D-Bus connection for the lifetime of a portal screencast session.
pub(crate) struct PortalSession {
    _connection: DbusConnection,
    _session_handle: String,
    pub pipewire_fd: RawFd,
    pub stream: PortalStream,
}

impl PortalSession {
    pub(crate) fn open() -> Result<Self, CaptureError> {
        liucast_log::info!("capture::portal", "ScreenCast open: connecting session bus");
        let connection = DbusConnection::connect_session()?;
        let suffix = unique_token();
        let create_token = format!("liucast_create_{suffix}");
        let session_token = format!("liucast_session_{suffix}");
        liucast_log::debug!("capture::portal", "CreateSession");
        let created = connection.create_session(&create_token, &session_token)?;
        let session_handle = created.session_handle.ok_or_else(|| {
            CaptureError::Backend("portal CreateSession response has no session_handle".into())
        })?;
        let select_token = format!("liucast_select_{suffix}");
        // A saved restore token lets the compositor re-approve the same source
        // without asking the user again; fresh sessions persist the new one.
        let restore_token = std::env::var("LIOCAST_PORTAL_RESTORE_TOKEN")
            .ok()
            .or_else(|| {
                restore_token_path()
                    .and_then(|path| std::fs::read_to_string(path).ok())
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });
        let selected = connection.select_sources(
            &session_handle,
            &select_token,
            restore_token.as_deref().filter(|value| !value.is_empty()),
        )?;
        liucast_log::debug!(
            "capture::portal",
            "SelectSources ok restore_token={}",
            if restore_token
                .as_deref()
                .is_some_and(|value| !value.is_empty())
            {
                "present [REDACTED]"
            } else {
                "absent"
            }
        );
        let start_token = format!("liucast_start_{suffix}");
        liucast_log::info!(
            "capture::portal",
            "Start (waiting for compositor permission dialog if needed)"
        );
        let started = connection.start(&session_handle, &start_token)?;
        if let Some(token) = started
            .restore_token
            .as_deref()
            .or(selected.restore_token.as_deref())
            .filter(|value| !value.is_empty())
        {
            if let Some(path) = restore_token_path() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&path, token);
            }
        }
        let stream = started
            .streams
            .into_iter()
            .next()
            .ok_or_else(|| CaptureError::Backend("portal Start returned no streams".into()))?;
        let pipewire_fd = connection.open_pipewire_remote(&session_handle)?;
        liucast_log::info!(
            "capture::portal",
            "stream node={} size={}x{} mapping={} source_type={} pipewire_fd_ok=true",
            stream.node_id,
            stream.width,
            stream.height,
            stream.mapping_id,
            stream.source_type
        );
        if std::env::var_os("LIOCAST_CAPTURE_DEBUG").is_some() {
            eprintln!(
                "portal: session={} node={} size={}x{} mapping={} source_type={} fd={}",
                session_handle,
                stream.node_id,
                stream.width,
                stream.height,
                stream.mapping_id,
                stream.source_type,
                pipewire_fd
            );
        }
        Ok(Self {
            _connection: connection,
            _session_handle: session_handle,
            pipewire_fd,
            stream,
        })
    }

    pub(crate) fn node_id(&self) -> u32 {
        self.stream.node_id
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        (self.stream.width, self.stream.height)
    }

    pub(crate) fn take_pipewire_fd(&mut self) -> RawFd {
        std::mem::replace(&mut self.pipewire_fd, -1)
    }
}

fn unique_token() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}_{}", std::process::id(), counter)
}
