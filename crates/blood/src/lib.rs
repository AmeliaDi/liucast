use std::cell::RefCell;
#[cfg(not(blood_stub))]
use std::ffi::c_char;
use std::ffi::CStr;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

mod engine;
pub use engine::{
    compile_fragment, dag_adts_header, dag_branch_masks, dag_branch_targets, dag_bypass_scope,
    dag_classify_rewires, dag_compile, dag_declared_conversion, dag_degradation, dag_flv_header,
    dag_flv_tag_header, dag_flv_tag_header_batch, dag_macro_budget, dag_nominal_availability,
    dag_order, dag_param_ok, dag_plan, dag_preset_topology, dag_primary_route,
    dag_primary_source_route, dag_reachability, dag_reaches, dag_recommend_gpus,
    dag_reconnect_delay, dag_reconnect_delay_batch, dag_resolve_conversion,
    dag_resolve_conversion_batch, dag_rgb_stages, dag_rtmp_basic_header_len, dag_scale_plan,
    dag_scale_plan_batch, dag_solo_scope, dag_validate_rewires, ebml_append_track_entry,
    ebml_block, ebml_cluster_prefix, ebml_document_prefix, ebml_element_prefix, ebml_header,
    ebml_read_element, ebml_streaming_header, ebml_track, ebml_track_kind, ebml_track_media,
    ebml_uint, mask_rgba, mp4_box, mp4_fragment_fields, mp4_movie_init, mp4_run_samples,
    mp4_sample_entry, mp4_track_init, pace_video, replay_start, shade_rgba, widget_branch,
    widget_events, widget_metrics, widget_profile_order, widget_raster, widget_theme,
    DagAvailability, DagBypass, DagDependency, DagEffectiveness, DagMedia, DagOrderError,
    DagRewireMode, DagStep, EbmlElement, EbmlHeader, EbmlTrackKind, EbmlTrackMedia,
    FragmentLanguage, Mp4Box, Mp4FragmentBox, Mp4FragmentFields, Mp4Sample, Mp4TrackInit, RgbStage,
    RgbStages, VideoPacing, WidgetEventTarget, WidgetMetric, WidgetProfileNode,
    WIDGET_PROFILE_LIMIT,
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CallbackSnapshot {
    pub calls: usize,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BloodError {
    Unavailable(String),
    OutputTooSmall,
    BloodStatus(i32),
    BloodTrap { code: i32, message: String },
}

impl fmt::Display for BloodError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) => write!(f, "Blood runtime unavailable: {message}"),
            Self::OutputTooSmall => write!(f, "Blood output buffer is too small"),
            Self::BloodStatus(status) => write!(f, "Blood returned status {status}"),
            Self::BloodTrap { code, message } => write!(f, "Blood trap {code}: {message}"),
        }
    }
}

impl std::error::Error for BloodError {}

pub type ProbeError = BloodError;

thread_local! {
    static CALLBACK_STATE: RefCell<CallbackSnapshot> = RefCell::new(CallbackSnapshot::default());
    static BLOOD_THREAD: BloodThreadGuard = BloodThreadGuard::new();
}

struct BloodThreadGuard {
    registration: Result<(), BloodError>,
}

impl BloodThreadGuard {
    fn new() -> Self {
        let registration = global_runtime().and_then(|runtime| {
            let status = runtime.thread_enter();
            if !THREAD_GUARD_LOGGED.swap(true, Ordering::Relaxed) {
                liucast_log::debug!("blood::ffi", "blood_thread_enter status={status}");
            }
            if status == 0 {
                Ok(())
            } else {
                Err(BloodError::BloodStatus(status))
            }
        });
        Self { registration }
    }
}

impl Drop for BloodThreadGuard {
    fn drop(&mut self) {
        if self.registration.is_err() {
            return;
        }
        if let Ok(runtime) = global_runtime() {
            runtime.thread_leave();
            liucast_log::trace!("blood::ffi", "blood_thread_leave");
        }
    }
}

/// Emit bytes from Blood into the Rust callback.
///
/// # Safety
///
/// `data` must be null only when `len` is zero, or point to `len` readable bytes
/// for the duration of the call. The function catches Rust panics and never
/// unwinds into Blood.
#[no_mangle]
pub unsafe extern "C" fn liucast_host_emit(data: *const u8, len: usize) {
    liucast_log::trace!(
        "blood::ffi",
        "liucast_host_emit entry data={} len={}",
        if data.is_null() { "null" } else { "non-null" },
        len
    );
    let _ = std::panic::catch_unwind(|| {
        let bytes = if len == 0 {
            &[]
        } else if data.is_null() {
            return;
        } else {
            // SAFETY: The caller guarantees `len` readable bytes for the call.
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        CALLBACK_STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.calls += 1;
            state.bytes.clear();
            state.bytes.extend_from_slice(bytes);
        });
        liucast_log::trace!("blood::ffi", "liucast_host_emit stored len={len}");
    });
}

pub fn take_callback_snapshot() -> CallbackSnapshot {
    CALLBACK_STATE.with(|state| std::mem::take(&mut *state.borrow_mut()))
}

pub struct BloodRuntime {
    #[cfg(all(not(blood_stub), target_os = "windows"))]
    library: windows::WindowsLibrary,
    #[cfg(any(blood_stub, not(target_os = "windows")))]
    _private: (),
}

impl BloodRuntime {
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, BloodError> {
        liucast_log::debug!(
            "blood::ffi",
            "load_from_path path={} abi=slice-v1",
            path.as_ref().display()
        );
        #[cfg(blood_stub)]
        {
            let _ = path;
            liucast_log::warn!(
                "blood::ffi",
                "load_from_path: blood_stub build, runtime unavailable"
            );
            Err(BloodError::Unavailable(
                "Blood was not built for this target; rerun without LIOCAST_BLOOD_SKIP_BUILD"
                    .into(),
            ))
        }
        #[cfg(all(not(blood_stub), target_os = "windows"))]
        {
            let library = windows::WindowsLibrary::open(path.as_ref())?;
            liucast_log::info!("blood::ffi", "Blood DLL loaded");
            Ok(Self { library })
        }
        #[cfg(all(not(blood_stub), not(target_os = "windows")))]
        {
            let _ = path;
            liucast_log::info!("blood::ffi", "Blood static library linked (slice ABI)");
            Ok(Self { _private: () })
        }
    }

    pub fn load_default() -> Result<Self, BloodError> {
        #[cfg(target_os = "windows")]
        {
            // Resolution order: runtime `LIOCAST_BLOOD_LIBRARY`, a DLL shipped
            // next to the executable (self-contained copy), then the build-time
            // path (useful while running out of target/<triple>/<profile>).
            if let Some(path) =
                std::env::var_os("LIOCAST_BLOOD_LIBRARY").filter(|path| !path.is_empty())
            {
                return Self::load_from_path(std::path::PathBuf::from(path));
            }
            let sibling = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join("liucast_blood_probe.dll")));
            if let Some(path) = sibling.filter(|path| path.is_file()) {
                return Self::load_from_path(path);
            }
            let from_env = option_env!("LIOCAST_BLOOD_LIBRARY")
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from);
            let path =
                from_env.unwrap_or_else(|| std::path::PathBuf::from("liucast_blood_probe.dll"));
            Self::load_from_path(path)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self::load_from_path("")
        }
    }

    pub fn probe(&self, input: &[u8]) -> Result<Vec<u8>, BloodError> {
        self.probe_with_capacity(input, input.len())
    }

    pub fn probe_with_capacity(
        &self,
        input: &[u8],
        capacity: usize,
    ) -> Result<Vec<u8>, BloodError> {
        BLOOD_THREAD.with(|thread| thread.registration.clone())?;
        liucast_log::trace!(
            "blood::ffi",
            "probe_with_capacity entry input_len={} output_len={} input_ptr={} output_ptr={}",
            input.len(),
            capacity,
            if input.is_empty() { "null" } else { "non-null" },
            if capacity == 0 { "null" } else { "non-null" }
        );
        let mut output = vec![0_u8; capacity];
        let input_ptr = if input.is_empty() {
            std::ptr::null()
        } else {
            input.as_ptr()
        };
        let output_ptr = if output.is_empty() {
            std::ptr::null_mut()
        } else {
            output.as_mut_ptr()
        };

        let status = self.probe_raw(input_ptr, input.len(), output_ptr, output.len())?;
        let trap_code = self.trap_code();
        liucast_log::trace!(
            "blood::ffi",
            "probe_with_capacity return status={status} trap_code={trap_code} input_len={} output_len={}",
            input.len(),
            output.len()
        );
        if trap_code != 0 {
            let message = self.trap_message();
            liucast_log::error!(
                "blood::ffi",
                "Blood trap code={trap_code} message_len={}",
                message.len()
            );
            return Err(BloodError::BloodTrap {
                code: trap_code,
                message,
            });
        }
        match status {
            0 => Ok(output),
            1 => Err(BloodError::OutputTooSmall),
            other => Err(BloodError::BloodStatus(other)),
        }
    }

    fn probe_raw(
        &self,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        output_len: usize,
    ) -> Result<i32, BloodError> {
        #[cfg(blood_stub)]
        {
            let _ = (input, input_len, output, output_len);
            liucast_log::debug!("blood::ffi", "probe_raw: blood_stub build");
            Err(BloodError::Unavailable(
                "Blood runtime was not built".into(),
            ))
        }

        #[cfg(all(not(blood_stub), target_os = "windows"))]
        {
            // SAFETY: pointers come from live slices or are null with length 0.
            Ok(unsafe { (self.library.probe)(input, input_len, output, output_len) })
        }
        #[cfg(all(not(blood_stub), not(target_os = "windows")))]
        {
            // TODO(opt-hw): FFI call overhead matters only for tiny/high-frequency
            // commands; batch commands before considering custom assembly stubs.
            // SAFETY: pointers come from live slices or are null with length 0.
            Ok(unsafe { liucast_blood_probe(input, input_len, output, output_len) })
        }
    }

    fn studio_layout(&self, input: &[u32], output: &mut [u32]) -> Result<(), BloodError> {
        BLOOD_THREAD.with(|thread| thread.registration.clone())?;
        #[cfg(blood_stub)]
        {
            let _ = (input, output);
            Err(BloodError::Unavailable(
                "Blood runtime was not built".into(),
            ))
        }
        #[cfg(all(not(blood_stub), target_os = "windows"))]
        // SAFETY: exclusive output and immutable input slices remain live for this call.
        let status = unsafe {
            (self.library.studio_layout)(
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
            )
        };
        #[cfg(all(not(blood_stub), not(target_os = "windows")))]
        // SAFETY: generated Blood ABI uses u32 pointer/length pairs for these slices.
        let status = unsafe {
            liucast_blood_studio_layout_v1(
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
            )
        };
        #[cfg(not(blood_stub))]
        {
            let code = self.trap_code();
            if code != 0 {
                return Err(BloodError::BloodTrap {
                    code,
                    message: self.trap_message(),
                });
            }
            match status {
                0 => Ok(()),
                1 => Err(BloodError::OutputTooSmall),
                status => Err(BloodError::BloodStatus(status)),
            }
        }
    }

    fn trap_code(&self) -> i32 {
        #[cfg(blood_stub)]
        {
            0
        }
        #[cfg(all(not(blood_stub), target_os = "windows"))]
        {
            // SAFETY: the DLL exports the standard Blood runtime symbol.
            unsafe { (self.library.trap_code)() }
        }
        #[cfg(all(not(blood_stub), not(target_os = "windows")))]
        {
            // SAFETY: the static library exports the standard Blood runtime symbol.
            unsafe { blood_last_trap_code() }
        }
    }

    fn trap_message(&self) -> String {
        let pointer: *const std::ffi::c_char = {
            #[cfg(blood_stub)]
            {
                std::ptr::null()
            }
            #[cfg(all(not(blood_stub), target_os = "windows"))]
            {
                // SAFETY: the DLL exports the standard Blood runtime symbol.
                unsafe { (self.library.trap_message)() }
            }
            #[cfg(all(not(blood_stub), not(target_os = "windows")))]
            {
                // SAFETY: the static library exports the standard Blood runtime symbol.
                unsafe { blood_last_trap_msg() }
            }
        };
        if pointer.is_null() {
            String::new()
        } else {
            // SAFETY: Blood guarantees a NUL-terminated trap message on this thread.
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        }
    }

    fn thread_enter(&self) -> i32 {
        #[cfg(blood_stub)]
        {
            0
        }
        #[cfg(all(not(blood_stub), target_os = "windows"))]
        {
            // SAFETY: the DLL exports the standard Blood runtime symbol.
            unsafe { (self.library.thread_enter)() }
        }
        #[cfg(all(not(blood_stub), not(target_os = "windows")))]
        {
            // SAFETY: the static library exports the standard Blood runtime symbol.
            unsafe { blood_thread_enter() }
        }
    }

    fn thread_leave(&self) {
        #[cfg(blood_stub)]
        {}
        #[cfg(all(not(blood_stub), target_os = "windows"))]
        {
            // SAFETY: the DLL exports the standard Blood runtime symbol.
            unsafe { (self.library.thread_leave)() }
        }
        #[cfg(all(not(blood_stub), not(target_os = "windows")))]
        {
            // SAFETY: the static library exports the standard Blood runtime symbol.
            unsafe { blood_thread_leave() }
        }
    }
}

#[cfg(all(not(blood_stub), not(target_os = "windows")))]
unsafe extern "C" {
    fn liucast_blood_probe(
        input_ptr: *const u8,
        input_len: usize,
        output_ptr: *mut u8,
        output_len: usize,
    ) -> i32;

    fn blood_thread_enter() -> i32;
    fn liucast_blood_studio_layout_v1(
        input: *const u32,
        input_len: usize,
        output: *mut u32,
        output_len: usize,
    ) -> i32;
    fn blood_thread_leave();
    fn blood_last_trap_code() -> i32;
    fn blood_last_trap_msg() -> *const c_char;
}

static RUNTIME: OnceLock<Result<BloodRuntime, BloodError>> = OnceLock::new();
static THREAD_GUARD_LOGGED: AtomicBool = AtomicBool::new(false);

pub fn load(path: impl AsRef<Path>) -> Result<(), BloodError> {
    let runtime = BloodRuntime::load_from_path(path)?;
    RUNTIME
        .set(Ok(runtime))
        .map_err(|_| BloodError::Unavailable("Blood runtime already initialized".into()))?;
    Ok(())
}

pub fn global_runtime() -> Result<&'static BloodRuntime, BloodError> {
    RUNTIME
        .get_or_init(BloodRuntime::load_default)
        .as_ref()
        .map_err(|error| error.clone())
}

pub fn roundtrip(input: &[u8]) -> Result<Vec<u8>, BloodError> {
    global_runtime()?.probe(input)
}

pub fn roundtrip_with_capacity(input: &[u8], capacity: usize) -> Result<Vec<u8>, BloodError> {
    global_runtime()?.probe_with_capacity(input, capacity)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StudioGeometry {
    pub left_width: u16,
    pub right_width: u16,
    pub monitor_height: u16,
    pub top: i32,
}

pub fn studio_design(
    width: u32,
    height: u32,
    state: [u32; 8],
    action: u32,
    x: u32,
    y: u32,
) -> Result<Vec<u32>, BloodError> {
    let mut input = [0; 16];
    input[..4].copy_from_slice(&[2, width, height, action]);
    input[4..12].copy_from_slice(&state);
    input[12] = x;
    input[13] = y;
    studio_design_reply(&input)
}

/// Live engine metadata and bounded ASCII labels, never frames or credentials.
pub fn studio_design_live(
    width: u32,
    height: u32,
    state: [u32; 8],
    payload: &[u32],
) -> Result<Vec<u32>, BloodError> {
    studio_design_message(3, width, height, state, payload)
}

pub fn studio_design_editor(
    width: u32,
    height: u32,
    state: [u32; 8],
    payload: &[u32],
) -> Result<Vec<u32>, BloodError> {
    studio_design_message(4, width, height, state, payload)
}

fn studio_design_message(
    version: u32,
    width: u32,
    height: u32,
    state: [u32; 8],
    payload: &[u32],
) -> Result<Vec<u32>, BloodError> {
    let mut input = vec![version, width, height, 0];
    input.extend_from_slice(&state);
    input.extend_from_slice(&[0; 4]);
    input.extend_from_slice(payload);
    studio_design_reply(&input)
}

fn studio_design_reply(input: &[u32]) -> Result<Vec<u32>, BloodError> {
    let mut output = vec![0; 8192];
    global_runtime()?.studio_layout(input, &mut output)?;
    let length = output[1] as usize;
    if output[0] != 2 || !(10..=output.len()).contains(&length) {
        return Err(BloodError::Unavailable(
            "invalid independent design reply".into(),
        ));
    }
    output.truncate(length);
    Ok(output)
}

pub fn studio_geometry(
    width: u32,
    height: u32,
    left: u16,
    right: u16,
    monitors: u16,
) -> Result<StudioGeometry, BloodError> {
    let input = [
        1,
        width,
        height,
        u32::from(left),
        u32::from(right),
        u32::from(monitors),
    ];
    let mut output = [0; 5];
    global_runtime()?.studio_layout(&input, &mut output)?;
    if output[0] != 1
        || output[1] < 148
        || output[1] > 960
        || output[2] < 180
        || output[2] > 960
        || output[3] < 130
        || output[3] > 720
        || output[4] != 56 + output[3]
    {
        return Err(BloodError::Unavailable(
            "invalid studio layout ABI reply".into(),
        ));
    }

    Ok(StudioGeometry {
        left_width: output[1] as u16,
        right_width: output[2] as u16,
        monitor_height: output[3] as u16,
        top: output[4] as i32,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StudioLiteGeometry {
    pub physical: [usize; 2],
    pub logical: [usize; 2],
    pub scale: usize,
    pub panels: [i32; 3],
    pub canvas: [i32; 4],
}

pub const STUDIO_SCOPE_SAMPLES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StudioMonitorFit {
    pub image: [i32; 4],
    pub insets: [[i32; 2]; 2],
}

pub fn studio_monitor_fit(
    viewport: [u32; 2],
    source: [u32; 2],
) -> Result<StudioMonitorFit, BloodError> {
    let [w, h] = viewport;
    if w > i32::MAX as u32 || h > i32::MAX as u32 {
        return Err(BloodError::BloodStatus(2));
    }
    let mut output = [0; 9];
    global_runtime()?.studio_layout(&[7, w, h, source[0], source[1]], &mut output)?;
    let [version, x, y, fw, fh, ax, ay, tx, ty] = output;
    if version != 7
        || !(1..=w).contains(&fw)
        || !(1..=h).contains(&fh)
        || x != (w - fw) / 2
        || y != (h - fh) / 2
        || ax > fw / 4
        || ay > fh / 4
        || tx > fw / 4
        || ty > fh / 4
        || ax > tx
        || ay > ty
    {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(StudioMonitorFit {
        image: [x, y, fw, fh].map(|value| value as i32),
        insets: [[ax as i32, ay as i32], [tx as i32, ty as i32]],
    })
}

pub fn studio_graph_zoom(
    previous: u16,
    steps: i32,
    cursor_offset: [i32; 2],
    pan: [i32; 2],
) -> Result<(u16, [i32; 2]), BloodError> {
    let [x, y] = cursor_offset.map(|v| v as u32);
    let [pan_x, pan_y] = pan.map(|v| v as u32);
    let mut reply = [0; 4];
    global_runtime()?.studio_layout(
        &[8, u32::from(previous), steps as u32, x, y, pan_x, pan_y],
        &mut reply,
    )?;
    let [8, zoom, x, y] = reply else {
        return Err(BloodError::BloodStatus(-1));
    };
    if !(25..=200).contains(&zoom) {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok((zoom as u16, [x as i32, y as i32]))
}

pub enum GraphPointerTransform {
    Point([i32; 2]),
    Delta,
    Pan([i32; 2]),
}

pub fn studio_graph_pointer(
    transform: GraphPointerTransform,
    zoom: u16,
    position: [i32; 2],
    origin: [i32; 2],
) -> Result<[i32; 2], BloodError> {
    let (mode, pan) = match transform {
        GraphPointerTransform::Point(pan) => (0, pan),
        GraphPointerTransform::Delta => (1, [0; 2]),
        GraphPointerTransform::Pan(pan) => (2, pan),
    };
    let [x, y] = position.map(|value| value as u32);
    let [ox, oy] = origin.map(|value| value as u32);
    let [px, py] = pan.map(|value| value as u32);
    let mut reply = [0; 3];
    global_runtime()?.studio_layout(
        &[9, mode, u32::from(zoom), x, y, ox, oy, px, py],
        &mut reply,
    )?;
    let [9, x, y] = reply else {
        return Err(BloodError::BloodStatus(-1));
    };
    Ok([x as i32, y as i32])
}

pub fn studio_panel_resize(axis: u8, extent: u32, cursor: u32) -> Result<u16, BloodError> {
    let bounds = match axis {
        0 => 120..=320,
        1 => 140..=360,
        2 => 100..=280,
        _ => return Err(BloodError::BloodStatus(2)),
    };
    let mut reply = [0; 2];
    global_runtime()?.studio_layout(&[10, u32::from(axis), extent, cursor], &mut reply)?;
    match reply {
        [10, size] if bounds.contains(&size) => Ok(size as u16),
        _ => Err(BloodError::BloodStatus(-1)),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StudioTheme {
    pub background: u32,
    pub panel: u32,
    pub card: u32,
    pub grid: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub preview: u32,
    pub program: u32,
    pub video_port: u32,
    pub audio_port: u32,
    pub widget_port: u32,
    pub control_port: u32,
    pub title_px: u32,
    pub toolbar_h: u32,
    pub status_h: u32,
}

pub fn studio_theme() -> Result<StudioTheme, BloodError> {
    let mut output = [0; 17];
    global_runtime()?.studio_layout(&[11], &mut output)?;
    if output[0] != 11
        || output[1] != 0x121418
        || output[7] != 0xe0a14a
        || output[8] != 0x3d8bfd
        || output[9] != 0xe23d3d
        || output[14] != 13
        || output[15] != 38
        || output[16] != 24
    {
        return Err(BloodError::Unavailable(
            "invalid studio theme ABI reply".into(),
        ));
    }
    Ok(StudioTheme {
        background: output[1],
        panel: output[2],
        card: output[3],
        grid: output[4],
        text: output[5],
        muted: output[6],
        accent: output[7],
        preview: output[8],
        program: output[9],
        video_port: output[10],
        audio_port: output[11],
        widget_port: output[12],
        control_port: output[13],
        title_px: output[14],
        toolbar_h: output[15],
        status_h: output[16],
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StudioCatalogEntry {
    pub input_class: u32,
    pub output_class: u32,
    pub inspector_rows: u32,
    pub video_filter: bool,
    pub audio_filter: bool,
}

pub fn studio_catalog_describe(
    family: u32,
    variant: u32,
) -> Result<StudioCatalogEntry, BloodError> {
    let mut output = [0; 6];
    global_runtime()?.studio_layout(&[12, family, variant], &mut output)?;
    if output[0] != 12 {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(StudioCatalogEntry {
        input_class: output[1],
        output_class: output[2],
        inspector_rows: output[3],
        video_filter: output[4] != 0,
        audio_filter: output[5] != 0,
    })
}

pub fn studio_catalog_counts() -> Result<[u32; 4], BloodError> {
    let mut output = [0; 5];
    global_runtime()?.studio_layout(&[13], &mut output)?;
    if output != [13, 5, 12, 9, 9] {
        return Err(BloodError::Unavailable(
            "invalid studio catalog ABI reply".into(),
        ));
    }
    Ok([output[1], output[2], output[3], output[4]])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StudioEncodePlan {
    pub bitrate_kbps: u32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub live: bool,
}

pub fn studio_encode_plan(
    bitrate_kbps: u32,
    fps: u32,
    width: u32,
    height: u32,
    codec: u32,
) -> Result<StudioEncodePlan, BloodError> {
    let mut output = [0; 6];
    global_runtime()?.studio_layout(&[14, bitrate_kbps, fps, width, height, codec], &mut output)?;
    if output[0] != 14 || output[3] == 0 || output[4] == 0 {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(StudioEncodePlan {
        bitrate_kbps: output[1],
        fps: output[2],
        width: output[3],
        height: output[4],
        live: output[5] != 0,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StudioMixerPlan {
    pub gain_milli: u32,
    pub gate_milli: u32,
    pub limiter: bool,
}

pub fn studio_mixer_plan(
    gain_db: i8,
    mute: bool,
    gate: bool,
    gate_db: i8,
    limiter: bool,
) -> Result<StudioMixerPlan, BloodError> {
    let gain = u32::from((i16::from(gain_db.clamp(-60, 12)) + 60) as u16);
    let gate_word = u32::from((i16::from(gate_db.clamp(-60, 0)) + 60) as u16);
    let mut output = [0; 4];
    global_runtime()?.studio_layout(
        &[
            15,
            gain,
            u32::from(mute),
            u32::from(gate),
            gate_word,
            u32::from(limiter),
        ],
        &mut output,
    )?;
    if output[0] != 15 {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(StudioMixerPlan {
        gain_milli: output[1],
        gate_milli: output[2],
        limiter: output[3] != 0,
    })
}

pub fn studio_luma_scope(samples: &[u32]) -> Result<[u32; 16], BloodError> {
    if samples.is_empty() || samples.len() > STUDIO_SCOPE_SAMPLES {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = [6; STUDIO_SCOPE_SAMPLES + 1];
    input[1..=samples.len()].copy_from_slice(samples);
    let mut output = [0; 17];
    global_runtime()?.studio_layout(&input[..=samples.len()], &mut output)?;
    let mut bins = [0; 16];
    bins.copy_from_slice(&output[1..]);
    if output[0] != 6 || bins.iter().copied().map(u64::from).sum::<u64>() != samples.len() as u64 {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(bins)
}

pub fn studio_lite_geometry(
    width: u32,
    height: u32,
    scale: u16,
    panels: [u16; 3],
) -> Result<StudioLiteGeometry, BloodError> {
    let [left, right, monitors] = panels.map(u32::from);
    let input = [5, width, height, u32::from(scale), left, right, monitors];
    let mut output = [0; 11];
    global_runtime()?.studio_layout(&input, &mut output)?;
    let [version, width, height, scale, w, h, left, right, monitors, cw, ch] = output;
    if version != 5
        || !(960..=3840).contains(&width)
        || !(540..=2160).contains(&height)
        || !(100..=150).contains(&scale)
        || !(960..=3840).contains(&w)
        || !(540..=2160).contains(&h)
        || w != (width * 100).div_ceil(scale)
        || h != (height * 100).div_ceil(scale)
        || !(120..=w / 4).contains(&left)
        || !(140..=w / 3).contains(&right)
        || !(100..=h / 2).contains(&monitors)
        || cw != w - left - right - 8
        || ch != h - 103 - monitors
    {
        return Err(BloodError::Unavailable(
            "invalid Studio Lite geometry reply".into(),
        ));
    }
    Ok(StudioLiteGeometry {
        physical: [width as usize, height as usize],
        logical: [w as usize, h as usize],
        scale: scale as usize,
        panels: [left as i32, right as i32, monitors as i32],
        canvas: [left as i32 + 4, monitors as i32 + 79, cw as i32, ch as i32],
    })
}
#[cfg(all(not(blood_stub), target_os = "windows"))]
mod windows {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    type ProbeFn = unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> i32;
    type StudioLayoutFn = unsafe extern "C" fn(*const u32, usize, *mut u32, usize) -> i32;
    type VideoPacingFn = unsafe extern "C" fn(*const u64, usize, *mut u64, usize) -> i32;
    type TrapCodeFn = unsafe extern "C" fn() -> i32;
    type TrapMessageFn = unsafe extern "C" fn() -> *const c_char;
    type ThreadEnterFn = unsafe extern "C" fn() -> i32;
    type ThreadLeaveFn = unsafe extern "C" fn();

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(path: *const u16) -> *mut c_void;
        fn GetProcAddress(
            module: *mut c_void,
            name: *const u8,
        ) -> Option<unsafe extern "system" fn() -> isize>;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    pub(super) struct WindowsLibrary {
        module: *mut c_void,
        pub(super) probe: ProbeFn,
        pub(super) studio_layout: StudioLayoutFn,
        pub(super) dag_order: Option<StudioLayoutFn>,
        pub(super) video_pacing: VideoPacingFn,
        pub(super) trap_code: TrapCodeFn,
        pub(super) trap_message: TrapMessageFn,
        pub(super) thread_enter: ThreadEnterFn,
        pub(super) thread_leave: ThreadLeaveFn,
    }

    // SAFETY: the library handle is reference-counted by the OS and the
    // function pointers are immutable after loading. Blood's runtime uses
    // per-thread trap state and explicit thread registration.
    unsafe impl Send for WindowsLibrary {}
    unsafe impl Sync for WindowsLibrary {}

    impl WindowsLibrary {
        // TODO(opt-hw): Windows uses dynamic symbol loading so Blood can be updated
        // independently; cache handles/symbols and batch FFI calls before
        // considering any assembly thunk.
        pub(super) fn open(path: &Path) -> Result<Self, BloodError> {
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 path.
            let module = unsafe { LoadLibraryW(wide.as_ptr()) };
            if module.is_null() {
                return Err(BloodError::Unavailable(format!(
                    "LoadLibraryW failed for {}",
                    path.display()
                )));
            }

            macro_rules! symbol {
                ($name:literal, $ty:ty) => {{
                    // SAFETY: `module` is valid; the symbol names include a NUL.
                    unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) }.map(|raw| {
                        // SAFETY: Blood's generated header defines this exact ABI.
                        unsafe {
                            std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(raw)
                        }
                    })
                }};
                (required $name:literal, $ty:ty) => {
                    symbol!($name, $ty).ok_or_else(|| {
                        BloodError::Unavailable(format!("missing Blood symbol {}", $name))
                    })?
                };
            }

            let loaded = (|| {
                Ok(Self {
                    module,
                    probe: symbol!(required "liucast_blood_probe_pure", ProbeFn),
                    studio_layout: symbol!(required "liucast_blood_studio_layout_v1", StudioLayoutFn),
                    dag_order: symbol!("liucast_blood_dag_order_v1", StudioLayoutFn),
                    video_pacing: symbol!(required "liucast_blood_video_pacing_v1", VideoPacingFn),
                    trap_code: symbol!(required "blood_last_trap_code", TrapCodeFn),
                    trap_message: symbol!(required "blood_last_trap_msg", TrapMessageFn),
                    thread_enter: symbol!(required "blood_thread_enter", ThreadEnterFn),
                    thread_leave: symbol!(required "blood_thread_leave", ThreadLeaveFn),
                })
            })();
            if loaded.is_err() {
                // SAFETY: symbol resolution failed before ownership was transferred.
                unsafe {
                    FreeLibrary(module);
                }
            }
            loaded
        }
    }

    impl Drop for WindowsLibrary {
        fn drop(&mut self) {
            // SAFETY: this handle came from LoadLibraryW and is owned here.
            unsafe {
                FreeLibrary(self.module);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_round_trip_matches_capabilities() {
        if cfg!(blood_skip_build) {
            return;
        }
        if cfg!(blood_stub) {
            assert!(global_runtime().is_err());
            return;
        }
        let response = roundtrip(b"portable").expect("runtime round trip");
        let expected: Vec<u8> = b"portable".iter().rev().copied().collect();
        assert_eq!(response, expected);
    }

    #[test]
    fn studio_geometry_uses_real_blood_and_rejects_invalid_commands() {
        if cfg!(blood_stub) {
            assert!(studio_geometry(1280, 720, 180, 220, 160).is_err());
            return;
        }
        for (width, height, left, right, monitors) in [
            (1280, 720, 180, 220, 160),
            (640, 360, 0, u16::MAX, u16::MAX),
            (3840, 2160, u16::MAX, 0, 0),
            (960, 540, 240, 240, 180),
        ] {
            let geometry = studio_geometry(width, height, left, right, monitors).unwrap();
            let width = width.clamp(960, 3840) as u16;
            let height = height.clamp(540, 2160) as u16;
            assert_eq!(
                geometry,
                StudioGeometry {
                    left_width: left.clamp(148, width / 4),
                    right_width: right.clamp(180, width / 4),
                    monitor_height: monitors.clamp(130, height / 3),
                    top: 56 + i32::from(monitors.clamp(130, height / 3))
                }
            );
        }
        assert_eq!(
            studio_geometry(0, 720, 180, 220, 160),
            Err(BloodError::BloodStatus(2))
        );
        let runtime = global_runtime().unwrap();
        assert_eq!(
            runtime.studio_layout(&[1, 1280], &mut [99; 5]),
            Err(BloodError::OutputTooSmall)
        );
        assert_eq!(
            runtime.studio_layout(&[2, 1280, 720, 180, 220, 160], &mut [99; 5]),
            Err(BloodError::BloodStatus(2))
        );
    }

    #[test]
    fn studio_theme_catalog_and_tools_use_real_blood() {
        if cfg!(blood_stub) {
            assert!(studio_theme().is_err());
            return;
        }
        let theme = studio_theme().unwrap();
        assert_eq!(theme.background, 0x121418);
        assert_eq!(theme.accent, 0xe0a14a);
        assert_eq!(studio_catalog_counts().unwrap(), [5, 12, 9, 9]);
        let luma = studio_catalog_describe(2, 4).unwrap();
        assert!(luma.video_filter && !luma.audio_filter);
        let gain = studio_catalog_describe(2, 6).unwrap();
        assert!(gain.audio_filter && !gain.video_filter);
        let plan = studio_encode_plan(100, 0, 1921, 1081, 0).unwrap();
        assert_eq!(plan.bitrate_kbps, 500);
        assert_eq!(plan.fps, 1);
        assert_eq!((plan.width, plan.height), (1920, 1080));
        assert!(plan.live);
        assert!(!studio_encode_plan(8000, 60, 1280, 720, 2).unwrap().live);
        let mixer = studio_mixer_plan(0, false, true, -40, true).unwrap();
        assert_eq!(mixer.gain_milli, 1000);
        assert!(mixer.gate_milli > 0 && mixer.limiter);
        assert_eq!(
            studio_mixer_plan(0, true, false, -40, false)
                .unwrap()
                .gain_milli,
            0
        );
    }

    #[test]
    fn planning_abi_v44_to_v55_matches_frozen_rules() {
        if cfg!(blood_stub) || cfg!(blood_skip_build) {
            return;
        }
        assert_eq!(dag_declared_conversion(2, 5).unwrap(), Some(6));
        assert_eq!(dag_declared_conversion(6, 1).unwrap(), None);
        assert_eq!(
            dag_resolve_conversion(1, 0, 2, 1, 1, 5).unwrap(),
            (0, Some(6))
        );
        assert_eq!(dag_resolve_conversion(1, 1, 5, 1, 2, 5).unwrap().0, 2);
        let twitch = dag_preset_topology(1).unwrap();
        assert_eq!(&twitch[..3], &[46, 5, 5]);
        assert!(dag_param_ok(5, 4).unwrap());
        assert!(!dag_param_ok(0, 1).unwrap());
        assert_eq!(dag_nominal_availability(4, 6, true).unwrap(), 0);
        assert_eq!(dag_nominal_availability(4, 6, false).unwrap(), 2);
        assert_eq!(
            dag_flv_header(true, true).unwrap(),
            [b'F', b'L', b'V', 1, 5, 0, 0, 0, 9, 0, 0, 0, 0]
        );
        assert_eq!(
            dag_flv_tag_header(9, 0x0102_0304, 5).unwrap(),
            [9, 0, 0, 5, 2, 3, 4, 1, 0, 0, 0]
        );
        assert_eq!(
            dag_scale_plan(1920, 1080, 1080, 1920, 0).unwrap(),
            [656, 0, 608, 1080, 0, 0, 1080, 1920, 1]
        );
        assert_eq!(dag_reconnect_delay(2, 100, 350).unwrap(), 350);
        assert_eq!(
            dag_recommend_gpus(&[(1, 1), (2, 0)]).unwrap(),
            (Some(1), Some(0))
        );
        assert_eq!(
            dag_adts_header(&[0xff, 0xf1, 0x4c, 0x80, 0x10, 0xff, 0xfc]).unwrap(),
            (7, 135)
        );
        assert_eq!(dag_rtmp_basic_header_len(0).unwrap(), 1);
        assert_eq!(dag_rtmp_basic_header_len(64).unwrap(), 2);
        assert_eq!(
            dag_resolve_conversion_batch(&[[1, 0, 2, 1, 1, 5], [1, 1, 5, 1, 2, 5]]).unwrap(),
            vec![(0, Some(6)), (2, None)]
        );
        assert_eq!(
            dag_flv_tag_header_batch(&[(9, 0x0102_0304, 5)]).unwrap(),
            vec![[9, 0, 0, 5, 2, 3, 4, 1, 0, 0, 0]]
        );
        assert_eq!(
            dag_scale_plan_batch(&[[1920, 1080, 1080, 1920, 0]]).unwrap(),
            vec![[656, 0, 608, 1080, 0, 0, 1080, 1920, 1]]
        );
        assert_eq!(
            dag_reconnect_delay_batch(&[(2, 100, 350)]).unwrap(),
            vec![350]
        );
        assert_eq!(dag_rtmp_basic_header_len(320).unwrap(), 3);
    }
}
