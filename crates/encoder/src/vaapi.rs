//! Dependency-free VA-API H.264 encoding through DRM render nodes.
//!
//! The FFI declarations in this module mirror libva 1.x's public C ABI. Only
//! plain integer/pointer records are used; C bitfield aggregates are represented
//! by their backing `uint32_t`, matching the little-endian Linux VA-API ABI.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::{File, OpenOptions};
use std::mem::{size_of, zeroed};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::ptr;

use liucast_codec::{
    BitstreamFormat, Codec, EncodedPacket, FrameRate, VideoCodec, VideoParameters, VideoProfile,
};

use crate::{
    Availability, EncoderBackend, EncoderBackendInfo, EncoderBackendKind, EncoderError,
    EncoderSession, EncoderSettings, PixelFormat, RateControl, VideoFrame,
};

const VA_STATUS_SUCCESS: c_int = 0;
const VA_ATTRIB_NOT_SUPPORTED: u32 = 0x8000_0000;
const VA_INVALID_ID: u32 = u32::MAX;
const VA_PROFILE_H264_MAIN: c_int = 6;
const VA_PROFILE_H264_HIGH: c_int = 7;
const VA_PROFILE_H264_CONSTRAINED_BASELINE: c_int = 13;
const VA_ENTRYPOINT_ENC_SLICE: c_int = 6;
const VA_ENTRYPOINT_ENC_SLICE_LP: c_int = 8;
const VA_CONFIG_ATTRIB_RT_FORMAT: c_int = 0;
const VA_CONFIG_ATTRIB_RATE_CONTROL: c_int = 5;
const VA_CONFIG_ATTRIB_ENC_PACKED_HEADERS: c_int = 10;
const VA_CONFIG_ATTRIB_MAX_PICTURE_WIDTH: c_int = 18;
const VA_CONFIG_ATTRIB_MAX_PICTURE_HEIGHT: c_int = 19;
const VA_RT_FORMAT_YUV420: u32 = 1;
const VA_RC_CBR: u32 = 2;
const VA_PROGRESSIVE: c_int = 1;
const VA_SURFACE_ATTRIB_SETTABLE: u32 = 2;
const VA_SURFACE_ATTRIB_PIXEL_FORMAT: c_int = 1;
const VA_GENERIC_VALUE_TYPE_INTEGER: c_int = 1;
const VA_FOURCC_NV12: u32 = 0x3231_564e;
const VA_LSB_FIRST: u32 = 1;
const VA_ENC_CODED_BUFFER_TYPE: c_int = 21;
const VA_ENC_SEQUENCE_PARAMETER_BUFFER_TYPE: c_int = 22;
const VA_ENC_PICTURE_PARAMETER_BUFFER_TYPE: c_int = 23;
const VA_ENC_SLICE_PARAMETER_BUFFER_TYPE: c_int = 24;
const VA_ENC_PACKED_HEADER_PARAMETER_BUFFER_TYPE: c_int = 25;
const VA_ENC_PACKED_HEADER_DATA_BUFFER_TYPE: c_int = 26;
const VA_ENC_MISC_PARAMETER_BUFFER_TYPE: c_int = 27;
const VA_ENC_MISC_PARAMETER_TYPE_FRAME_RATE: c_int = 0;
const VA_ENC_MISC_PARAMETER_TYPE_RATE_CONTROL: c_int = 1;
const VA_ENC_PACKED_HEADER_SEQUENCE: u32 = 1;
const VA_ENC_PACKED_HEADER_PICTURE: u32 = 2;
const VA_ENC_PACKED_HEADER_SLICE: u32 = 4;
const VA_PICTURE_H264_INVALID: u32 = 1;
const VA_PICTURE_H264_SHORT_TERM_REFERENCE: u32 = 8;
const VA_CODED_BUF_STATUS_BAD_BITSTREAM: u32 = 0x8000;
const RTLD_NOW: c_int = 2;

#[cfg_attr(not(target_env = "musl"), link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlerror() -> *const c_char;
}

struct Library {
    handle: *mut c_void,
}

impl Library {
    fn open(name: &'static CStr) -> Result<Self, String> {
        // SAFETY: `name` is NUL-terminated and remains alive for the call.
        let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return Err(dynamic_loader_error(name));
        }
        Ok(Self { handle })
    }

    unsafe fn symbol<T: Copy>(&self, name: &'static CStr) -> Result<T, String> {
        if size_of::<T>() != size_of::<*mut c_void>() {
            return Err("internal VA-API function-pointer size mismatch".into());
        }
        // SAFETY: dlerror is cleared before dlsym; a null result can still be a
        // valid symbol in general, so the loader's error state is authoritative.
        unsafe {
            let _ = dlerror();
        }
        // SAFETY: the handle is live and `name` is NUL-terminated.
        let symbol = unsafe { dlsym(self.handle, name.as_ptr()) };
        // SAFETY: dlerror returns either null or a thread-local NUL-terminated
        // diagnostic string.
        let error = unsafe { dlerror() };
        if !error.is_null() {
            // SAFETY: a non-null dlerror result is a valid C string.
            let message = unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned();
            return Err(format!("{}: {message}", name.to_string_lossy()));
        }
        if symbol.is_null() {
            return Err(format!("{} resolved to null", name.to_string_lossy()));
        }
        // SAFETY: VA-API exports functions with the exact signatures requested
        // by the caller. The size check above makes this representation valid.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&symbol) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: this object uniquely owns a live dlopen handle.
            let _ = unsafe { dlclose(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

fn dynamic_loader_error(name: &CStr) -> String {
    // SAFETY: dlerror is thread-local and returns null or a valid C string.
    let error = unsafe { dlerror() };
    if error.is_null() {
        format!("could not load {}", name.to_string_lossy())
    } else {
        // SAFETY: checked non-null above.
        format!(
            "could not load {}: {}",
            name.to_string_lossy(),
            unsafe { CStr::from_ptr(error) }.to_string_lossy()
        )
    }
}

macro_rules! cstr {
    ($name:literal) => {
        CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes())
            .expect("static VA-API symbol must be NUL-terminated")
    };
}

macro_rules! zero_default {
    ($($type:ty),+ $(,)?) => {
        $(
            impl Default for $type {
                fn default() -> Self {
                    // SAFETY: these are plain C records composed solely of
                    // integers, pointers, arrays and other zeroable C records.
                    unsafe { zeroed() }
                }
            }
        )+
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaConfigAttrib {
    type_: c_int,
    value: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union VaGenericValueData {
    i: i32,
    f: f32,
    p: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaGenericValue {
    type_: c_int,
    value: VaGenericValueData,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaSurfaceAttrib {
    type_: c_int,
    flags: u32,
    value: VaGenericValue,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VaImageFormat {
    fourcc: u32,
    byte_order: u32,
    bits_per_pixel: u32,
    depth: u32,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
    alpha_mask: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaImage {
    image_id: u32,
    format: VaImageFormat,
    buf: u32,
    width: u16,
    height: u16,
    data_size: u32,
    num_planes: u32,
    pitches: [u32; 3],
    offsets: [u32; 3],
    num_palette_entries: i32,
    entry_bytes: i32,
    component_order: [i8; 4],
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaPictureH264 {
    picture_id: u32,
    frame_idx: u32,
    flags: u32,
    top_field_order_cnt: i32,
    bottom_field_order_cnt: i32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaEncSequenceParameterBufferH264 {
    seq_parameter_set_id: u8,
    level_idc: u8,
    intra_period: u32,
    intra_idr_period: u32,
    ip_period: u32,
    bits_per_second: u32,
    max_num_ref_frames: u32,
    picture_width_in_mbs: u16,
    picture_height_in_mbs: u16,
    seq_fields: u32,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    num_ref_frames_in_pic_order_cnt_cycle: u8,
    offset_for_non_ref_pic: i32,
    offset_for_top_to_bottom_field: i32,
    offset_for_ref_frame: [i32; 256],
    frame_cropping_flag: u8,
    frame_crop_left_offset: u32,
    frame_crop_right_offset: u32,
    frame_crop_top_offset: u32,
    frame_crop_bottom_offset: u32,
    vui_parameters_present_flag: u8,
    vui_fields: u32,
    aspect_ratio_idc: u8,
    sar_width: u32,
    sar_height: u32,
    num_units_in_tick: u32,
    time_scale: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaEncPictureParameterBufferH264 {
    curr_pic: VaPictureH264,
    reference_frames: [VaPictureH264; 16],
    coded_buf: u32,
    pic_parameter_set_id: u8,
    seq_parameter_set_id: u8,
    last_picture: u8,
    frame_num: u16,
    pic_init_qp: u8,
    num_ref_idx_l0_active_minus1: u8,
    num_ref_idx_l1_active_minus1: u8,
    chroma_qp_index_offset: i8,
    second_chroma_qp_index_offset: i8,
    pic_fields: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaEncSliceParameterBufferH264 {
    macroblock_address: u32,
    num_macroblocks: u32,
    macroblock_info: u32,
    slice_type: u8,
    pic_parameter_set_id: u8,
    idr_pic_id: u16,
    pic_order_cnt_lsb: u16,
    delta_pic_order_cnt_bottom: i32,
    delta_pic_order_cnt: [i32; 2],
    direct_spatial_mv_pred_flag: u8,
    num_ref_idx_active_override_flag: u8,
    num_ref_idx_l0_active_minus1: u8,
    num_ref_idx_l1_active_minus1: u8,
    ref_pic_list0: [VaPictureH264; 32],
    ref_pic_list1: [VaPictureH264; 32],
    luma_log2_weight_denom: u8,
    chroma_log2_weight_denom: u8,
    luma_weight_l0_flag: u8,
    luma_weight_l0: [i16; 32],
    luma_offset_l0: [i16; 32],
    chroma_weight_l0_flag: u8,
    chroma_weight_l0: [[i16; 2]; 32],
    chroma_offset_l0: [[i16; 2]; 32],
    luma_weight_l1_flag: u8,
    luma_weight_l1: [i16; 32],
    luma_offset_l1: [i16; 32],
    chroma_weight_l1_flag: u8,
    chroma_weight_l1: [[i16; 2]; 32],
    chroma_offset_l1: [[i16; 2]; 32],
    cabac_init_idc: u8,
    slice_qp_delta: i8,
    disable_deblocking_filter_idc: u8,
    slice_alpha_c0_offset_div2: i8,
    slice_beta_offset_div2: i8,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaEncMiscParameterRateControl {
    bits_per_second: u32,
    target_percentage: u32,
    window_size: u32,
    initial_qp: u32,
    min_qp: u32,
    basic_unit_size: u32,
    rc_flags: u32,
    icq_quality_factor: u32,
    max_qp: u32,
    quality_factor: u32,
    target_frame_size: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MiscRateControl {
    type_: c_int,
    data: VaEncMiscParameterRateControl,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaEncMiscParameterFrameRate {
    framerate: u32,
    framerate_flags: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MiscFrameRate {
    type_: c_int,
    data: VaEncMiscParameterFrameRate,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaEncPackedHeaderParameterBuffer {
    type_: u32,
    bit_length: u32,
    has_emulation_bytes: u8,
    reserved: [u32; 4],
}

#[derive(Debug)]
struct PackedHeader {
    data: Vec<u8>,
    bit_length: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaCodedBufferSegment {
    size: u32,
    bit_offset: u32,
    status: u32,
    reserved: u32,
    buf: *mut c_void,
    next: *mut c_void,
    va_reserved: [u32; 4],
}

zero_default!(
    VaConfigAttrib,
    VaGenericValueData,
    VaGenericValue,
    VaSurfaceAttrib,
    VaImage,
    VaPictureH264,
    VaEncSequenceParameterBufferH264,
    VaEncPictureParameterBufferH264,
    VaEncSliceParameterBufferH264,
    VaEncMiscParameterRateControl,
    MiscRateControl,
    VaEncMiscParameterFrameRate,
    MiscFrameRate,
    VaEncPackedHeaderParameterBuffer,
    VaCodedBufferSegment,
);

type VaDisplayHandle = *mut c_void;
type VaInitialize = unsafe extern "C" fn(VaDisplayHandle, *mut c_int, *mut c_int) -> c_int;
type VaTerminate = unsafe extern "C" fn(VaDisplayHandle) -> c_int;
type VaErrorStr = unsafe extern "C" fn(c_int) -> *const c_char;
type VaQueryVendorString = unsafe extern "C" fn(VaDisplayHandle) -> *const c_char;
type VaMaxNum = unsafe extern "C" fn(VaDisplayHandle) -> c_int;
type VaQueryConfigProfiles = unsafe extern "C" fn(VaDisplayHandle, *mut c_int, *mut c_int) -> c_int;
type VaQueryConfigEntrypoints =
    unsafe extern "C" fn(VaDisplayHandle, c_int, *mut c_int, *mut c_int) -> c_int;
type VaGetConfigAttributes =
    unsafe extern "C" fn(VaDisplayHandle, c_int, c_int, *mut VaConfigAttrib, c_int) -> c_int;
type VaCreateConfig = unsafe extern "C" fn(
    VaDisplayHandle,
    c_int,
    c_int,
    *mut VaConfigAttrib,
    c_int,
    *mut u32,
) -> c_int;
type VaDestroyConfig = unsafe extern "C" fn(VaDisplayHandle, u32) -> c_int;
type VaQuerySurfaceAttributes =
    unsafe extern "C" fn(VaDisplayHandle, u32, *mut VaSurfaceAttrib, *mut u32) -> c_int;
type VaCreateSurfaces = unsafe extern "C" fn(
    VaDisplayHandle,
    u32,
    u32,
    u32,
    *mut u32,
    u32,
    *mut VaSurfaceAttrib,
    u32,
) -> c_int;
type VaDestroySurfaces = unsafe extern "C" fn(VaDisplayHandle, *mut u32, c_int) -> c_int;
type VaCreateContext = unsafe extern "C" fn(
    VaDisplayHandle,
    u32,
    c_int,
    c_int,
    c_int,
    *mut u32,
    c_int,
    *mut u32,
) -> c_int;
type VaDestroyContext = unsafe extern "C" fn(VaDisplayHandle, u32) -> c_int;
type VaCreateBuffer =
    unsafe extern "C" fn(VaDisplayHandle, u32, c_int, u32, u32, *mut c_void, *mut u32) -> c_int;
type VaDestroyBuffer = unsafe extern "C" fn(VaDisplayHandle, u32) -> c_int;
type VaMapBuffer = unsafe extern "C" fn(VaDisplayHandle, u32, *mut *mut c_void) -> c_int;
type VaUnmapBuffer = unsafe extern "C" fn(VaDisplayHandle, u32) -> c_int;
type VaBeginPicture = unsafe extern "C" fn(VaDisplayHandle, u32, u32) -> c_int;
type VaRenderPicture = unsafe extern "C" fn(VaDisplayHandle, u32, *mut u32, c_int) -> c_int;
type VaEndPicture = unsafe extern "C" fn(VaDisplayHandle, u32) -> c_int;
type VaSyncSurface = unsafe extern "C" fn(VaDisplayHandle, u32) -> c_int;
type VaSyncBuffer = unsafe extern "C" fn(VaDisplayHandle, u32, u64) -> c_int;
type VaCreateImage =
    unsafe extern "C" fn(VaDisplayHandle, *mut VaImageFormat, c_int, c_int, *mut VaImage) -> c_int;
type VaDestroyImage = unsafe extern "C" fn(VaDisplayHandle, u32) -> c_int;
#[allow(clippy::too_many_arguments)]
type VaPutImage = unsafe extern "C" fn(
    VaDisplayHandle,
    u32,
    u32,
    c_int,
    c_int,
    u32,
    u32,
    c_int,
    c_int,
    u32,
    u32,
) -> c_int;
type VaGetDisplayDrm = unsafe extern "C" fn(c_int) -> VaDisplayHandle;

struct VaApi {
    // Drop the DRM wrapper before its libva dependency.
    _drm: Library,
    _va: Library,
    initialize: VaInitialize,
    terminate: VaTerminate,
    error_str: VaErrorStr,
    query_vendor_string: VaQueryVendorString,
    max_num_profiles: VaMaxNum,
    max_num_entrypoints: VaMaxNum,
    query_config_profiles: VaQueryConfigProfiles,
    query_config_entrypoints: VaQueryConfigEntrypoints,
    get_config_attributes: VaGetConfigAttributes,
    create_config: VaCreateConfig,
    destroy_config: VaDestroyConfig,
    query_surface_attributes: VaQuerySurfaceAttributes,
    create_surfaces: VaCreateSurfaces,
    destroy_surfaces: VaDestroySurfaces,
    create_context: VaCreateContext,
    destroy_context: VaDestroyContext,
    create_buffer: VaCreateBuffer,
    destroy_buffer: VaDestroyBuffer,
    map_buffer: VaMapBuffer,
    unmap_buffer: VaUnmapBuffer,
    begin_picture: VaBeginPicture,
    render_picture: VaRenderPicture,
    end_picture: VaEndPicture,
    sync_surface: VaSyncSurface,
    sync_buffer: VaSyncBuffer,
    create_image: VaCreateImage,
    destroy_image: VaDestroyImage,
    put_image: VaPutImage,
    get_display_drm: VaGetDisplayDrm,
}

impl VaApi {
    fn load() -> Result<Self, String> {
        let va = Library::open(cstr!("libva.so.2"))?;
        let drm = Library::open(cstr!("libva-drm.so.2"))?;
        macro_rules! va_symbol {
            ($name:literal, $type:ty) => {
                // SAFETY: each symbol is declared with its public libva ABI.
                unsafe { va.symbol::<$type>(cstr!($name))? }
            };
        }
        Ok(Self {
            initialize: va_symbol!("vaInitialize", VaInitialize),
            terminate: va_symbol!("vaTerminate", VaTerminate),
            error_str: va_symbol!("vaErrorStr", VaErrorStr),
            query_vendor_string: va_symbol!("vaQueryVendorString", VaQueryVendorString),
            max_num_profiles: va_symbol!("vaMaxNumProfiles", VaMaxNum),
            max_num_entrypoints: va_symbol!("vaMaxNumEntrypoints", VaMaxNum),
            query_config_profiles: va_symbol!("vaQueryConfigProfiles", VaQueryConfigProfiles),
            query_config_entrypoints: va_symbol!(
                "vaQueryConfigEntrypoints",
                VaQueryConfigEntrypoints
            ),
            get_config_attributes: va_symbol!("vaGetConfigAttributes", VaGetConfigAttributes),
            create_config: va_symbol!("vaCreateConfig", VaCreateConfig),
            destroy_config: va_symbol!("vaDestroyConfig", VaDestroyConfig),
            query_surface_attributes: va_symbol!(
                "vaQuerySurfaceAttributes",
                VaQuerySurfaceAttributes
            ),
            create_surfaces: va_symbol!("vaCreateSurfaces", VaCreateSurfaces),
            destroy_surfaces: va_symbol!("vaDestroySurfaces", VaDestroySurfaces),
            create_context: va_symbol!("vaCreateContext", VaCreateContext),
            destroy_context: va_symbol!("vaDestroyContext", VaDestroyContext),
            create_buffer: va_symbol!("vaCreateBuffer", VaCreateBuffer),
            destroy_buffer: va_symbol!("vaDestroyBuffer", VaDestroyBuffer),
            map_buffer: va_symbol!("vaMapBuffer", VaMapBuffer),
            unmap_buffer: va_symbol!("vaUnmapBuffer", VaUnmapBuffer),
            begin_picture: va_symbol!("vaBeginPicture", VaBeginPicture),
            render_picture: va_symbol!("vaRenderPicture", VaRenderPicture),
            end_picture: va_symbol!("vaEndPicture", VaEndPicture),
            sync_surface: va_symbol!("vaSyncSurface", VaSyncSurface),
            sync_buffer: va_symbol!("vaSyncBuffer", VaSyncBuffer),
            create_image: va_symbol!("vaCreateImage", VaCreateImage),
            destroy_image: va_symbol!("vaDestroyImage", VaDestroyImage),
            put_image: va_symbol!("vaPutImage", VaPutImage),
            // SAFETY: vaGetDisplayDRM has the exact public libva-drm ABI.
            get_display_drm: unsafe { drm.symbol::<VaGetDisplayDrm>(cstr!("vaGetDisplayDRM"))? },
            _drm: drm,
            _va: va,
        })
    }
}

struct VaDisplay {
    api: VaApi,
    _file: File,
    handle: VaDisplayHandle,
    path: PathBuf,
    initialized: bool,
    major: c_int,
    minor: c_int,
}

// SAFETY: a session uniquely owns its display and never accesses it
// concurrently. VA-API displays may be moved between threads when synchronized
// externally, which `EncoderSession: Send` provides by requiring `&mut self`.
unsafe impl Send for VaDisplay {}

impl VaDisplay {
    fn open(path: &Path) -> Result<Self, EncoderError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| {
                EncoderError::Backend(format!(
                    "cannot open DRM render node {}: {error}",
                    path.display()
                ))
            })?;
        let api = VaApi::load().map_err(EncoderError::Backend)?;
        // SAFETY: the file descriptor remains owned by the returned object for
        // at least as long as the VA display.
        let handle = unsafe { (api.get_display_drm)(file.as_raw_fd()) };
        if handle.is_null() {
            return Err(EncoderError::Backend(format!(
                "vaGetDisplayDRM returned null for {}",
                path.display()
            )));
        }
        let mut display = Self {
            api,
            _file: file,
            handle,
            path: path.to_path_buf(),
            initialized: false,
            major: 0,
            minor: 0,
        };
        // SAFETY: the display handle is valid and both version pointers refer
        // to initialized storage owned by this object.
        let status = unsafe {
            (display.api.initialize)(display.handle, &mut display.major, &mut display.minor)
        };
        display.check("vaInitialize", status)?;
        display.initialized = true;
        Ok(display)
    }

    fn check(&self, operation: &str, status: c_int) -> Result<(), EncoderError> {
        if status == VA_STATUS_SUCCESS {
            return Ok(());
        }
        // SAFETY: vaErrorStr returns a static NUL-terminated string for every
        // VAStatus value.
        let message = unsafe { (self.api.error_str)(status) };
        let message = if message.is_null() {
            "unknown VA-API error".into()
        } else {
            // SAFETY: checked non-null above.
            unsafe { CStr::from_ptr(message) }
                .to_string_lossy()
                .into_owned()
        };
        Err(EncoderError::Backend(format!(
            "{operation} failed on {}: {message} (VAStatus {status})",
            self.path.display()
        )))
    }

    fn vendor(&self) -> String {
        // SAFETY: the display is initialized and the returned string is owned
        // by libva, remaining valid until vaTerminate.
        let vendor = unsafe { (self.api.query_vendor_string)(self.handle) };
        if vendor.is_null() {
            "unknown VA-API driver".into()
        } else {
            // SAFETY: checked non-null above.
            unsafe { CStr::from_ptr(vendor) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

impl Drop for VaDisplay {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: all contexts, buffers, images and surfaces owned by the
            // session are destroyed before this display is terminated.
            let _ = unsafe { (self.api.terminate)(self.handle) };
            self.initialized = false;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VaapiEntrypoint {
    EncSlice,
    EncSliceLp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaapiProfileCapabilities {
    pub profile: VideoProfile,
    pub entrypoints: Vec<VaapiEntrypoint>,
    pub cbr: bool,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaapiCapabilities {
    pub device: PathBuf,
    pub driver: String,
    pub api_major: i32,
    pub api_minor: i32,
    pub profiles: Vec<VaapiProfileCapabilities>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaapiSmokeReport {
    pub device: PathBuf,
    pub driver: String,
    pub profile: VideoProfile,
    pub entrypoint: VaapiEntrypoint,
    pub frames: u32,
    pub packets: usize,
    pub keyframes: usize,
    pub encoded_bytes: usize,
    pub nal_unit_types: Vec<u8>,
}

#[derive(Clone, Copy)]
struct ConfigSupport {
    max_width: Option<u32>,
    max_height: Option<u32>,
    packed_headers: u32,
}

pub struct VaapiBackend {
    requested_device: Option<PathBuf>,
    selected_device: Option<PathBuf>,
    info: EncoderBackendInfo,
}

impl Default for VaapiBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl VaapiBackend {
    pub fn new() -> Self {
        let requested_device = std::env::var_os("LIOCAST_VAAPI_DEVICE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self::with_optional_device(requested_device)
    }

    pub fn with_device(path: impl Into<PathBuf>) -> Self {
        Self::with_optional_device(Some(path.into()))
    }

    fn with_optional_device(requested_device: Option<PathBuf>) -> Self {
        let mut backend = Self {
            requested_device,
            selected_device: None,
            info: EncoderBackendInfo {
                kind: EncoderBackendKind::Vaapi,
                name: "VA-API H.264 DRM encoder".into(),
                hardware: true,
                supported_codecs: vec![Codec::Video(VideoCodec::H264)],
                availability: Availability::Unavailable,
                reason: "VA-API was not probed".into(),
            },
        };
        match probe_devices(backend.requested_device.as_deref(), true) {
            Ok(capabilities) => {
                backend.info.availability = Availability::Live;
                backend.info.reason = format!(
                    "{}: VA display, H.264 config/context and NV12 surfaces opened; real encoding is not marked verified by detection",
                    capabilities.driver
                );
                backend.selected_device = Some(capabilities.device);
            }
            Err(error) => {
                backend.info.availability = if Path::new("/dev/dri").is_dir() {
                    Availability::Detected
                } else {
                    Availability::Unavailable
                };
                backend.info.reason = error.to_string();
            }
        }
        backend
    }

    /// Opens a VA display, queries all requested H.264 profiles and encode
    /// entrypoints, and verifies that a small NV12 encoding session can open.
    pub fn probe(&self) -> Result<VaapiCapabilities, EncoderError> {
        probe_devices(self.requested_device.as_deref(), true)
    }

    /// Encodes generated RGBA frames through the real backend and validates
    /// every returned Annex-B packet. This never changes `Availability` to a
    /// separate "verified" state; that policy belongs to the hardware probe.
    pub fn smoke_test(
        &self,
        settings: &EncoderSettings,
        frame_count: u32,
    ) -> Result<VaapiSmokeReport, EncoderError> {
        if frame_count == 0 {
            return Err(EncoderError::InvalidConfig(
                "VA-API smoke test requires at least one frame".into(),
            ));
        }
        let mut session = self.open_session(settings)?;
        let mut packets = 0_usize;
        let mut keyframes = 0_usize;
        let mut encoded_bytes = 0_usize;
        let mut nal_unit_types = Vec::new();
        let video = settings.video.as_ref().ok_or_else(|| {
            EncoderError::InvalidConfig("VA-API smoke test requires video".into())
        })?;
        for index in 0..frame_count {
            let mut data = vec![0_u8; video.width as usize * video.height as usize * 4];
            for (pixel_index, pixel) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = pixel_index % video.width as usize;
                let y = pixel_index / video.width as usize;
                pixel[0] = (x as u32 * 255 / video.width.max(1)) as u8;
                pixel[1] = (y as u32 * 255 / video.height.max(1)) as u8;
                pixel[2] = (index * 37).wrapping_add(x as u32) as u8;
                pixel[3] = 255;
            }
            let pts = i64::from(index);
            let frame = VideoFrame {
                width: video.width,
                height: video.height,
                format: PixelFormat::Rgba8,
                stride: video.width as usize * 4,
                pts,
                dts: pts,
                timebase_num: video.frame_rate.denominator,
                timebase_den: video.frame_rate.numerator,
                data,
            };
            let expected_keyframe = index.is_multiple_of(settings.keyframe_interval);
            let expected_duration = frame_duration(&frame, session.frame_rate);
            for packet in session.encode_video(&frame)? {
                packet.validate().map_err(|error| {
                    EncoderError::Backend(format!("invalid VA-API packet metadata: {error}"))
                })?;
                if packet.codec != Codec::Video(VideoCodec::H264)
                    || packet.format != BitstreamFormat::AnnexB
                    || packet.track_id != 1
                    || packet.pts != pts
                    || packet.dts != pts
                    || packet.timebase_num != frame.timebase_num
                    || packet.timebase_den != frame.timebase_den
                    || packet.duration != expected_duration
                    || packet.keyframe != expected_keyframe
                {
                    return Err(EncoderError::Backend(format!(
                        "VA-API packet metadata mismatch at frame {index}: {packet:?}"
                    )));
                }
                let summary = validate_annexb(
                    &packet.data,
                    expected_keyframe,
                    session.profile,
                    session.width,
                    session.height,
                )?;
                packets += 1;
                keyframes += usize::from(packet.keyframe);
                encoded_bytes += packet.data.len();
                nal_unit_types.extend(summary.types);
            }
        }
        for _ in 0..2 {
            if !session.flush()?.is_empty() {
                return Err(EncoderError::Backend(
                    "synchronous VA-API flush returned duplicate packets".into(),
                ));
            }
        }
        if packets != frame_count as usize {
            return Err(EncoderError::Backend(format!(
                "VA-API returned {packets} packets for {frame_count} input frames"
            )));
        }
        Ok(VaapiSmokeReport {
            device: session.display.path.clone(),
            driver: session.display.vendor(),
            profile: session.profile,
            entrypoint: session.entrypoint,
            frames: frame_count,
            packets,
            keyframes,
            encoded_bytes,
            nal_unit_types,
        })
    }

    fn open_session(&self, settings: &EncoderSettings) -> Result<VaapiSession, EncoderError> {
        let Some(path) = self.selected_device.as_deref() else {
            return Err(EncoderError::NotLive {
                backend: EncoderBackendKind::Vaapi,
                reason: self.info.reason.clone(),
            });
        };
        let display = VaDisplay::open(path)?;
        let capabilities = query_capabilities(&display)?;
        VaapiSession::open(display, &capabilities, settings)
    }
}

impl EncoderBackend for VaapiBackend {
    fn info(&self) -> EncoderBackendInfo {
        self.info.clone()
    }

    fn open(&self, settings: &EncoderSettings) -> Result<Box<dyn EncoderSession>, EncoderError> {
        Ok(Box::new(self.open_session(settings)?))
    }
}

fn render_nodes(requested: Option<&Path>) -> Result<Vec<PathBuf>, EncoderError> {
    if let Some(path) = requested {
        return Ok(vec![path.to_path_buf()]);
    }
    let entries = std::fs::read_dir("/dev/dri").map_err(|error| {
        EncoderError::Backend(format!("cannot enumerate /dev/dri render nodes: {error}"))
    })?;
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix("renderD").is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit())
                    })
                })
        })
        .collect();
    paths.sort();
    if paths.is_empty() {
        return Err(EncoderError::Backend(
            "no /dev/dri/renderD* nodes were found".into(),
        ));
    }
    Ok(paths)
}

fn probe_devices(
    requested: Option<&Path>,
    verify_session: bool,
) -> Result<VaapiCapabilities, EncoderError> {
    let paths = render_nodes(requested)?;
    let mut errors = Vec::new();
    for path in paths {
        let attempt: Result<VaapiCapabilities, EncoderError> = (|| {
            let display = VaDisplay::open(&path)?;
            let capabilities = query_capabilities(&display)?;
            if verify_session {
                let mut video =
                    VideoParameters::new(VideoCodec::H264, 128, 128, FrameRate::fps(30));
                video.bitrate_kbps = 1_000;
                let mut settings = EncoderSettings::new(Some(video), None);
                settings.rate_control = RateControl::Cbr {
                    bitrate_kbps: 1_000,
                };
                settings.keyframe_interval = 30;
                let session = VaapiSession::open(display, &capabilities, &settings)?;
                drop(session);
            }
            Ok(capabilities)
        })();
        match attempt {
            Ok(capabilities) => return Ok(capabilities),
            Err(error) => errors.push(format!("{}: {error}", path.display())),
        }
    }
    Err(EncoderError::Backend(format!(
        "no usable VA-API H.264 session: {}",
        errors.join("; ")
    )))
}

fn query_config(
    display: &VaDisplay,
    profile: c_int,
    entrypoint: c_int,
) -> Result<Option<ConfigSupport>, EncoderError> {
    let mut attributes = [
        VaConfigAttrib {
            type_: VA_CONFIG_ATTRIB_RT_FORMAT,
            value: 0,
        },
        VaConfigAttrib {
            type_: VA_CONFIG_ATTRIB_RATE_CONTROL,
            value: 0,
        },
        VaConfigAttrib {
            type_: VA_CONFIG_ATTRIB_ENC_PACKED_HEADERS,
            value: 0,
        },
        VaConfigAttrib {
            type_: VA_CONFIG_ATTRIB_MAX_PICTURE_WIDTH,
            value: 0,
        },
        VaConfigAttrib {
            type_: VA_CONFIG_ATTRIB_MAX_PICTURE_HEIGHT,
            value: 0,
        },
    ];
    // SAFETY: the attribute array is writable and its length is exact.
    let status = unsafe {
        (display.api.get_config_attributes)(
            display.handle,
            profile,
            entrypoint,
            attributes.as_mut_ptr(),
            attributes.len() as c_int,
        )
    };
    display.check("vaGetConfigAttributes", status)?;
    if attributes[0].value == VA_ATTRIB_NOT_SUPPORTED
        || attributes[0].value & VA_RT_FORMAT_YUV420 == 0
        || attributes[1].value == VA_ATTRIB_NOT_SUPPORTED
        || attributes[1].value & VA_RC_CBR == 0
    {
        return Ok(None);
    }
    let dimension = |attribute: VaConfigAttrib| {
        (attribute.value != VA_ATTRIB_NOT_SUPPORTED && attribute.value != 0)
            .then_some(attribute.value)
    };
    let packed_headers = if attributes[2].value == VA_ATTRIB_NOT_SUPPORTED {
        0
    } else {
        attributes[2].value
            & (VA_ENC_PACKED_HEADER_SEQUENCE
                | VA_ENC_PACKED_HEADER_PICTURE
                | VA_ENC_PACKED_HEADER_SLICE)
    };
    Ok(Some(ConfigSupport {
        max_width: dimension(attributes[3]),
        max_height: dimension(attributes[4]),
        packed_headers,
    }))
}

fn query_capabilities(display: &VaDisplay) -> Result<VaapiCapabilities, EncoderError> {
    // SAFETY: the display is initialized.
    let max_profiles = unsafe { (display.api.max_num_profiles)(display.handle) };
    if !(1..=256).contains(&max_profiles) {
        return Err(EncoderError::Backend(format!(
            "vaMaxNumProfiles returned invalid value {max_profiles}"
        )));
    }
    let mut profiles = vec![0 as c_int; max_profiles as usize];
    let mut profile_count = 0 as c_int;
    // SAFETY: the profile vector has the advertised capacity.
    let status = unsafe {
        (display.api.query_config_profiles)(
            display.handle,
            profiles.as_mut_ptr(),
            &mut profile_count,
        )
    };
    display.check("vaQueryConfigProfiles", status)?;
    if !(0..=max_profiles).contains(&profile_count) {
        return Err(EncoderError::Backend(format!(
            "vaQueryConfigProfiles returned invalid count {profile_count}"
        )));
    }
    profiles.truncate(profile_count as usize);

    // SAFETY: the display is initialized.
    let max_entrypoints = unsafe { (display.api.max_num_entrypoints)(display.handle) };
    if !(1..=64).contains(&max_entrypoints) {
        return Err(EncoderError::Backend(format!(
            "vaMaxNumEntrypoints returned invalid value {max_entrypoints}"
        )));
    }
    let requested = [
        (VA_PROFILE_H264_HIGH, VideoProfile::H264High),
        (VA_PROFILE_H264_MAIN, VideoProfile::H264Main),
        (
            VA_PROFILE_H264_CONSTRAINED_BASELINE,
            VideoProfile::H264Baseline,
        ),
    ];
    let mut supported = Vec::new();
    for (profile, public_profile) in requested {
        if !profiles.contains(&profile) {
            continue;
        }
        let mut entrypoints = vec![0 as c_int; max_entrypoints as usize];
        let mut entrypoint_count = 0 as c_int;
        // SAFETY: the entrypoint vector has the advertised capacity.
        let status = unsafe {
            (display.api.query_config_entrypoints)(
                display.handle,
                profile,
                entrypoints.as_mut_ptr(),
                &mut entrypoint_count,
            )
        };
        display.check("vaQueryConfigEntrypoints", status)?;
        if !(0..=max_entrypoints).contains(&entrypoint_count) {
            return Err(EncoderError::Backend(format!(
                "vaQueryConfigEntrypoints returned invalid count {entrypoint_count}"
            )));
        }
        entrypoints.truncate(entrypoint_count as usize);
        let mut usable = Vec::new();
        let mut max_width = None;
        let mut max_height = None;
        for (raw, public) in [
            (VA_ENTRYPOINT_ENC_SLICE, VaapiEntrypoint::EncSlice),
            (VA_ENTRYPOINT_ENC_SLICE_LP, VaapiEntrypoint::EncSliceLp),
        ] {
            if !entrypoints.contains(&raw) {
                continue;
            }
            if let Some(config) = query_config(display, profile, raw)? {
                usable.push(public);
                max_width = max_width.or(config.max_width);
                max_height = max_height.or(config.max_height);
            }
        }
        if !usable.is_empty() {
            supported.push(VaapiProfileCapabilities {
                profile: public_profile,
                entrypoints: usable,
                cbr: true,
                max_width,
                max_height,
            });
        }
    }
    if supported.is_empty() {
        return Err(EncoderError::Backend(
            "driver exposes no H.264 High/Main/ConstrainedBaseline EncSlice/EncSliceLP CBR configuration"
                .into(),
        ));
    }
    Ok(VaapiCapabilities {
        device: display.path.clone(),
        driver: display.vendor(),
        api_major: display.major,
        api_minor: display.minor,
        profiles: supported,
    })
}

fn va_profile(profile: VideoProfile) -> c_int {
    match profile {
        VideoProfile::H264High => VA_PROFILE_H264_HIGH,
        VideoProfile::H264Main => VA_PROFILE_H264_MAIN,
        VideoProfile::H264Baseline => VA_PROFILE_H264_CONSTRAINED_BASELINE,
        _ => VA_PROFILE_H264_HIGH,
    }
}

fn select_configuration(
    capabilities: &VaapiCapabilities,
    requested: VideoProfile,
) -> Result<(VideoProfile, VaapiEntrypoint), EncoderError> {
    let mut profiles = vec![requested];
    for fallback in [
        VideoProfile::H264High,
        VideoProfile::H264Main,
        VideoProfile::H264Baseline,
    ] {
        if !profiles.contains(&fallback) {
            profiles.push(fallback);
        }
    }
    for profile in profiles {
        let Some(capability) = capabilities
            .profiles
            .iter()
            .find(|capability| capability.profile == profile)
        else {
            continue;
        };
        for entrypoint in [VaapiEntrypoint::EncSlice, VaapiEntrypoint::EncSliceLp] {
            if capability.entrypoints.contains(&entrypoint) {
                return Ok((profile, entrypoint));
            }
        }
    }
    Err(EncoderError::InvalidConfig(
        "requested H.264 profile has no usable VA-API CBR fallback".into(),
    ))
}

struct VaapiSession {
    display: VaDisplay,
    config: u32,
    context: u32,
    surfaces: Vec<u32>,
    image: Option<VaImage>,
    width: u32,
    height: u32,
    coded_width: u32,
    coded_height: u32,
    frame_rate: FrameRate,
    bitrate_bps: u32,
    keyframe_interval: u32,
    profile: VideoProfile,
    entrypoint: VaapiEntrypoint,
    packed_headers: u32,
    level_idc: u8,
    frame_index: u64,
    previous_recon: Option<(u32, u32, u16)>,
}

impl VaapiSession {
    fn open(
        display: VaDisplay,
        capabilities: &VaapiCapabilities,
        settings: &EncoderSettings,
    ) -> Result<Self, EncoderError> {
        settings.validate()?;
        if let Some(audio) = &settings.audio {
            return Err(EncoderError::UnsupportedCodec {
                backend: EncoderBackendKind::Vaapi,
                codec: Codec::Audio(audio.codec),
            });
        }
        let video = settings
            .video
            .as_ref()
            .ok_or_else(|| EncoderError::InvalidConfig("VA-API requires a video stream".into()))?;
        if video.codec != VideoCodec::H264 {
            return Err(EncoderError::UnsupportedCodec {
                backend: EncoderBackendKind::Vaapi,
                codec: Codec::Video(video.codec),
            });
        }
        if settings.max_b_frames != 0 || video.max_b_frames != 0 {
            return Err(EncoderError::InvalidConfig(
                "VA-API H.264 backend requires max_b_frames=0".into(),
            ));
        }
        if settings.keyframe_interval == 0 {
            return Err(EncoderError::InvalidConfig(
                "VA-API keyframe_interval must be non-zero".into(),
            ));
        }
        if video.width < 2
            || video.height < 2
            || !video.width.is_multiple_of(2)
            || !video.height.is_multiple_of(2)
        {
            return Err(EncoderError::InvalidConfig(
                "VA-API NV12 input requires even, non-zero dimensions".into(),
            ));
        }
        if video.bit_depth != 8 || video.chroma != liucast_codec::ChromaSubsampling::Yuv420 {
            return Err(EncoderError::InvalidConfig(
                "VA-API H.264 backend supports only 8-bit YUV 4:2:0".into(),
            ));
        }
        if !(10..=255).contains(&video.level) {
            return Err(EncoderError::InvalidConfig(
                "H.264 level_idc must fit in 8 bits and be non-zero".into(),
            ));
        }
        let bitrate_kbps = match settings.rate_control {
            RateControl::Cbr { bitrate_kbps } => bitrate_kbps,
            _ => {
                return Err(EncoderError::InvalidConfig(
                    "VA-API H.264 backend supports CBR only".into(),
                ))
            }
        };
        let bitrate_bps = bitrate_kbps.checked_mul(1_000).ok_or_else(|| {
            EncoderError::InvalidConfig("CBR bitrate exceeds VA-API's 32-bit range".into())
        })?;
        let frame_rate = reduced_frame_rate(video.frame_rate)?;
        let (profile, entrypoint) = select_configuration(capabilities, video.profile)?;
        let raw_entrypoint = match entrypoint {
            VaapiEntrypoint::EncSlice => VA_ENTRYPOINT_ENC_SLICE,
            VaapiEntrypoint::EncSliceLp => VA_ENTRYPOINT_ENC_SLICE_LP,
        };
        let config_support = query_config(&display, va_profile(profile), raw_entrypoint)?
            .ok_or_else(|| {
                EncoderError::InvalidConfig(
                    "selected VA-API profile lost CBR/YUV420 support".into(),
                )
            })?;
        if config_support
            .max_width
            .is_some_and(|max| video.width > max)
            || config_support
                .max_height
                .is_some_and(|max| video.height > max)
        {
            return Err(EncoderError::InvalidConfig(format!(
                "{}x{} exceeds the selected VA-API configuration limits ({:?}x{:?})",
                video.width, video.height, config_support.max_width, config_support.max_height
            )));
        }
        let coded_width = align_16(video.width)?;
        let coded_height = align_16(video.height)?;
        if coded_width / 16 > u32::from(u16::MAX)
            || coded_height / 16 > u32::from(u16::MAX)
            || coded_width > c_int::MAX as u32
            || coded_height > c_int::MAX as u32
        {
            return Err(EncoderError::InvalidConfig(
                "video dimensions exceed VA-API/H.264 limits".into(),
            ));
        }

        let mut config = VA_INVALID_ID;
        let mut attributes = vec![
            VaConfigAttrib {
                type_: VA_CONFIG_ATTRIB_RT_FORMAT,
                value: VA_RT_FORMAT_YUV420,
            },
            VaConfigAttrib {
                type_: VA_CONFIG_ATTRIB_RATE_CONTROL,
                value: VA_RC_CBR,
            },
        ];
        if config_support.packed_headers != 0 {
            attributes.push(VaConfigAttrib {
                type_: VA_CONFIG_ATTRIB_ENC_PACKED_HEADERS,
                value: config_support.packed_headers,
            });
        }
        // SAFETY: the attribute array and output ID are valid for the call.
        let status = unsafe {
            (display.api.create_config)(
                display.handle,
                va_profile(profile),
                raw_entrypoint,
                attributes.as_mut_ptr(),
                attributes.len() as c_int,
                &mut config,
            )
        };
        display.check("vaCreateConfig(H264 CBR)", status)?;
        let mut session = Self {
            display,
            config,
            context: VA_INVALID_ID,
            surfaces: Vec::new(),
            image: None,
            width: video.width,
            height: video.height,
            coded_width,
            coded_height,
            frame_rate,
            bitrate_bps,
            keyframe_interval: settings.keyframe_interval,
            profile,
            entrypoint,
            packed_headers: config_support.packed_headers,
            level_idc: video.level as u8,
            frame_index: 0,
            previous_recon: None,
        };
        session.create_resources()?;
        Ok(session)
    }

    fn create_resources(&mut self) -> Result<(), EncoderError> {
        let pixel_format = self.nv12_surface_attribute()?;
        self.surfaces = vec![VA_INVALID_ID; 3];
        // Three surfaces are required: one CPU-upload input and two alternating
        // reconstructed references, avoiding read/write aliasing on P frames.
        // SAFETY: all arrays and attributes match their supplied lengths.
        let status = unsafe {
            (self.display.api.create_surfaces)(
                self.display.handle,
                VA_RT_FORMAT_YUV420,
                self.coded_width,
                self.coded_height,
                self.surfaces.as_mut_ptr(),
                self.surfaces.len() as u32,
                &pixel_format as *const VaSurfaceAttrib as *mut VaSurfaceAttrib,
                1,
            )
        };
        self.display.check("vaCreateSurfaces(NV12)", status)?;
        // SAFETY: the context references the live surface array and output ID.
        let status = unsafe {
            (self.display.api.create_context)(
                self.display.handle,
                self.config,
                self.coded_width as c_int,
                self.coded_height as c_int,
                VA_PROGRESSIVE,
                self.surfaces.as_mut_ptr(),
                self.surfaces.len() as c_int,
                &mut self.context,
            )
        };
        self.display.check("vaCreateContext(H264)", status)?;

        let mut format = VaImageFormat {
            fourcc: VA_FOURCC_NV12,
            byte_order: VA_LSB_FIRST,
            bits_per_pixel: 12,
            ..VaImageFormat::default()
        };
        let mut image = VaImage::default();
        // SAFETY: format and image pointers are valid and dimensions fit c_int.
        let status = unsafe {
            (self.display.api.create_image)(
                self.display.handle,
                &mut format,
                self.coded_width as c_int,
                self.coded_height as c_int,
                &mut image,
            )
        };
        self.display.check("vaCreateImage(NV12)", status)?;
        if image.format.fourcc != VA_FOURCC_NV12 || image.num_planes < 2 {
            // SAFETY: image creation succeeded, so its ID must be destroyed.
            unsafe {
                let _ = (self.display.api.destroy_image)(self.display.handle, image.image_id);
            }
            return Err(EncoderError::Backend(
                "VA-API did not create a two-plane NV12 upload image".into(),
            ));
        }
        self.image = Some(image);
        Ok(())
    }

    fn nv12_surface_attribute(&self) -> Result<VaSurfaceAttrib, EncoderError> {
        let mut count = 0_u32;
        // SAFETY: a null attribute pointer is explicitly permitted for sizing.
        let status = unsafe {
            (self.display.api.query_surface_attributes)(
                self.display.handle,
                self.config,
                ptr::null_mut(),
                &mut count,
            )
        };
        if status != VA_STATUS_SUCCESS && status != 0x0b {
            self.display
                .check("vaQuerySurfaceAttributes(size)", status)?;
        }
        if count == 0 || count > 1_024 {
            return Err(EncoderError::Backend(format!(
                "VA-API returned invalid surface attribute count {count}"
            )));
        }
        let mut attributes = vec![VaSurfaceAttrib::default(); count as usize];
        // SAFETY: the vector contains exactly `count` writable attributes.
        let status = unsafe {
            (self.display.api.query_surface_attributes)(
                self.display.handle,
                self.config,
                attributes.as_mut_ptr(),
                &mut count,
            )
        };
        self.display.check("vaQuerySurfaceAttributes", status)?;
        attributes.truncate((count as usize).min(attributes.len()));
        let supported = attributes.iter().any(|attribute| {
            attribute.type_ == VA_SURFACE_ATTRIB_PIXEL_FORMAT
                && attribute.flags & VA_SURFACE_ATTRIB_SETTABLE != 0
                // SAFETY: PixelFormat attributes use the integer union member.
                && unsafe { attribute.value.value.i } as u32 == VA_FOURCC_NV12
        });
        if !supported {
            return Err(EncoderError::Backend(
                "selected VA-API config cannot allocate settable NV12 surfaces".into(),
            ));
        }
        Ok(VaSurfaceAttrib {
            type_: VA_SURFACE_ATTRIB_PIXEL_FORMAT,
            flags: VA_SURFACE_ATTRIB_SETTABLE,
            value: VaGenericValue {
                type_: VA_GENERIC_VALUE_TYPE_INTEGER,
                value: VaGenericValueData {
                    i: VA_FOURCC_NV12 as i32,
                },
            },
        })
    }

    fn upload(&mut self, nv12: &[u8]) -> Result<(), EncoderError> {
        let image = self.image.ok_or_else(|| {
            EncoderError::Backend("VA-API upload image is not initialized".into())
        })?;
        validate_image_layout(&image, self.width, self.height, nv12.len())?;
        let mut mapped = ptr::null_mut();
        // SAFETY: the image buffer ID is live and the mapping output is valid.
        let status =
            unsafe { (self.display.api.map_buffer)(self.display.handle, image.buf, &mut mapped) };
        self.display.check("vaMapBuffer(NV12 upload)", status)?;
        if mapped.is_null() {
            return Err(EncoderError::Backend(
                "vaMapBuffer returned null for NV12 upload".into(),
            ));
        }
        // SAFETY: validate_image_layout proved both mapped planes are contained
        // in image.data_size and the packed source has all visible rows.
        unsafe {
            copy_nv12_to_mapped(mapped.cast::<u8>(), &image, nv12, self.width, self.height);
        }
        // SAFETY: this buffer was successfully mapped above.
        let status = unsafe { (self.display.api.unmap_buffer)(self.display.handle, image.buf) };
        self.display.check("vaUnmapBuffer(NV12 upload)", status)?;
        // SAFETY: source and destination rectangles refer to the full coded
        // image and surface created with identical dimensions.
        let status = unsafe {
            (self.display.api.put_image)(
                self.display.handle,
                self.surfaces[0],
                image.image_id,
                0,
                0,
                self.coded_width,
                self.coded_height,
                0,
                0,
                self.coded_width,
                self.coded_height,
            )
        };
        self.display.check("vaPutImage(NV12)", status)
    }

    fn encode(&mut self, frame: &VideoFrame) -> Result<Vec<EncodedPacket>, EncoderError> {
        if frame.dts > frame.pts {
            return Err(EncoderError::InvalidConfig(
                "input frame DTS exceeds PTS".into(),
            ));
        }
        if frame.timebase_num == 0 || frame.timebase_den == 0 {
            return Err(EncoderError::InvalidConfig(
                "input frame timebase must be non-zero".into(),
            ));
        }
        let nv12 = frame_to_nv12(frame, self.width, self.height)?;
        self.upload(&nv12)?;

        let keyframe = self
            .frame_index
            .is_multiple_of(u64::from(self.keyframe_interval));
        let within_gop = self.frame_index % u64::from(self.keyframe_interval);
        let frame_num = (within_gop % 256) as u16;
        let poc = ((within_gop * 2) % 256) as u16;
        let recon_index = 1 + (self.frame_index as usize % 2);
        let recon = self.surfaces[recon_index];
        let current_picture = picture_h264(recon, u32::from(frame_num), poc);
        let previous = if keyframe { None } else { self.previous_recon };
        let coded_size = coded_buffer_size(self.coded_width, self.coded_height)?;
        let display = &self.display;
        let mut buffers = BufferGuard::new(display);
        let coded = buffers.create_empty(
            self.context,
            VA_ENC_CODED_BUFFER_TYPE,
            coded_size,
            "VAEncCodedBufferType",
        )?;

        let mut render_ids = Vec::with_capacity(11);
        if keyframe {
            let sequence = self.sequence_parameters();
            let id = buffers.create_typed(
                self.context,
                VA_ENC_SEQUENCE_PARAMETER_BUFFER_TYPE,
                &sequence,
                "VAEncSequenceParameterBufferH264",
            )?;
            render_ids.push(id);
        }
        let rate = MiscRateControl {
            type_: VA_ENC_MISC_PARAMETER_TYPE_RATE_CONTROL,
            data: VaEncMiscParameterRateControl {
                bits_per_second: self.bitrate_bps,
                target_percentage: 100,
                window_size: 1_000,
                rc_flags: 1 << 1, // disable_frame_skip
                ..VaEncMiscParameterRateControl::default()
            },
        };
        render_ids.push(buffers.create_typed(
            self.context,
            VA_ENC_MISC_PARAMETER_BUFFER_TYPE,
            &rate,
            "VAEncMiscParameterRateControl",
        )?);
        let frame_rate = MiscFrameRate {
            type_: VA_ENC_MISC_PARAMETER_TYPE_FRAME_RATE,
            data: VaEncMiscParameterFrameRate {
                framerate: (self.frame_rate.denominator << 16) | self.frame_rate.numerator,
                ..VaEncMiscParameterFrameRate::default()
            },
        };
        render_ids.push(buffers.create_typed(
            self.context,
            VA_ENC_MISC_PARAMETER_BUFFER_TYPE,
            &frame_rate,
            "VAEncMiscParameterFrameRate",
        )?);
        let picture =
            self.picture_parameters(coded, current_picture, previous, keyframe, frame_num);
        render_ids.push(buffers.create_typed(
            self.context,
            VA_ENC_PICTURE_PARAMETER_BUFFER_TYPE,
            &picture,
            "VAEncPictureParameterBufferH264",
        )?);
        if keyframe && self.packed_headers & VA_ENC_PACKED_HEADER_SEQUENCE != 0 {
            let (parameter, data) = buffers.create_packed_header(
                self.context,
                VA_ENC_PACKED_HEADER_SEQUENCE,
                &self.packed_sps(),
                "VAEncPackedHeaderH264SPS",
            )?;
            render_ids.extend([parameter, data]);
        }
        if self.packed_headers & VA_ENC_PACKED_HEADER_PICTURE != 0 {
            let (parameter, data) = buffers.create_packed_header(
                self.context,
                VA_ENC_PACKED_HEADER_PICTURE,
                &self.packed_pps(),
                "VAEncPackedHeaderH264PPS",
            )?;
            render_ids.extend([parameter, data]);
        }
        if self.packed_headers & VA_ENC_PACKED_HEADER_SLICE != 0 {
            let (parameter, data) = buffers.create_packed_header(
                self.context,
                VA_ENC_PACKED_HEADER_SLICE,
                &self.packed_slice(keyframe, frame_num, poc),
                "VAEncPackedHeaderH264Slice",
            )?;
            render_ids.extend([parameter, data]);
        }
        let slice = self.slice_parameters(previous, keyframe, poc);
        render_ids.push(buffers.create_typed(
            self.context,
            VA_ENC_SLICE_PARAMETER_BUFFER_TYPE,
            &slice,
            "VAEncSliceParameterBufferH264",
        )?);

        // SAFETY: the input surface and context are live and no other picture is
        // active in this synchronous session.
        let begin_status =
            unsafe { (display.api.begin_picture)(display.handle, self.context, self.surfaces[0]) };
        display.check("vaBeginPicture(H264)", begin_status)?;
        // SAFETY: every render ID was created for this context and remains alive.
        let render_status = unsafe {
            (display.api.render_picture)(
                display.handle,
                self.context,
                render_ids.as_mut_ptr(),
                render_ids.len() as c_int,
            )
        };
        // Always close a successfully begun picture, including render failures.
        // SAFETY: the context is currently inside Begin/Render/End.
        let end_status = unsafe { (display.api.end_picture)(display.handle, self.context) };
        display.check("vaRenderPicture(H264)", render_status)?;
        display.check("vaEndPicture(H264)", end_status)?;
        // SAFETY: synchronization on the input surface waits for this encode.
        let sync_status = unsafe { (display.api.sync_surface)(display.handle, self.surfaces[0]) };
        display.check("vaSyncSurface(H264 encode)", sync_status)?;
        // Synchronize the exact coded buffer as well. Some drivers track the
        // input surface and the output bitstream with separate fences.
        let sync_status = unsafe { (display.api.sync_buffer)(display.handle, coded, u64::MAX) };
        display.check("vaSyncBuffer(H264 encode)", sync_status)?;
        let data = read_coded_buffer(display, coded)?;
        drop(buffers);

        let expected_keyframe = keyframe;
        let summary = validate_annexb(
            &data,
            expected_keyframe,
            self.profile,
            self.width,
            self.height,
        )?;
        let duration = frame_duration(frame, self.frame_rate);
        let packet = EncodedPacket::new(Codec::Video(VideoCodec::H264), frame.pts, data)
            .with_dts(frame.dts)
            .with_timebase(frame.timebase_num, frame.timebase_den)
            .with_duration(duration)
            .with_format(BitstreamFormat::AnnexB)
            .with_keyframe(summary.has_idr)
            .with_track(1);
        self.previous_recon = Some((recon, u32::from(frame_num), poc));
        self.frame_index = self
            .frame_index
            .checked_add(1)
            .ok_or_else(|| EncoderError::Backend("VA-API frame index overflow".into()))?;
        Ok(vec![packet])
    }

    fn packed_sps(&self) -> PackedHeader {
        let profile_idc = match self.profile {
            VideoProfile::H264Baseline => 66,
            VideoProfile::H264Main => 77,
            VideoProfile::H264High => 100,
            _ => unreachable!("VA-API selected a non-H.264 profile"),
        };
        let crop_right = (self.coded_width - self.width) / 2;
        let crop_bottom = (self.coded_height - self.height) / 2;
        let mut bits = BitWriter::default();
        bits.bits(profile_idc, 8);
        bits.bits(
            if self.profile == VideoProfile::H264Baseline {
                0xc0
            } else {
                0
            },
            8,
        );
        bits.bits(u32::from(self.level_idc), 8);
        bits.ue(0); // seq_parameter_set_id
        if self.profile == VideoProfile::H264High {
            bits.ue(1); // chroma_format_idc = 4:2:0
            bits.ue(0); // bit_depth_luma_minus8
            bits.ue(0); // bit_depth_chroma_minus8
            bits.bit(false); // qpprime_y_zero_transform_bypass_flag
            bits.bit(false); // seq_scaling_matrix_present_flag
        }
        bits.ue(4); // log2_max_frame_num_minus4: 8-bit frame_num
        bits.ue(0); // pic_order_cnt_type
        bits.ue(4); // log2_max_pic_order_cnt_lsb_minus4: 8-bit POC
        bits.ue(1); // max_num_ref_frames
        bits.bit(false); // gaps_in_frame_num_value_allowed_flag
        bits.ue(self.coded_width / 16 - 1);
        bits.ue(self.coded_height / 16 - 1);
        bits.bit(true); // frame_mbs_only_flag
        bits.bit(true); // direct_8x8_inference_flag
        bits.bit(crop_right != 0 || crop_bottom != 0);
        if crop_right != 0 || crop_bottom != 0 {
            bits.ue(0);
            bits.ue(crop_right);
            bits.ue(0);
            bits.ue(crop_bottom);
        }
        bits.bit(true); // vui_parameters_present_flag
        bits.bit(false); // aspect_ratio_info_present_flag
        bits.bit(false); // overscan_info_present_flag
        bits.bit(true); // video_signal_type_present_flag
        bits.bits(5, 3); // unspecified video_format
        bits.bit(false); // video_full_range_flag: studio range
        bits.bit(true); // colour_description_present_flag
        bits.bits(1, 8); // BT.709 colour primaries
        bits.bits(1, 8); // BT.709 transfer characteristics
        bits.bits(1, 8); // BT.709 matrix coefficients
        bits.bit(false); // chroma_loc_info_present_flag
        bits.bit(true); // timing_info_present_flag
        bits.bits(self.frame_rate.denominator, 32);
        bits.bits(self.frame_rate.numerator.saturating_mul(2), 32);
        bits.bit(true); // fixed_frame_rate_flag
        bits.bit(false); // nal_hrd_parameters_present_flag
        bits.bit(false); // vcl_hrd_parameters_present_flag
        bits.bit(false); // pic_struct_present_flag
        bits.bit(false); // bitstream_restriction_flag
        bits.rbsp_trailing_bits();
        bits.into_nal(0x67)
    }

    fn packed_pps(&self) -> PackedHeader {
        let mut bits = BitWriter::default();
        bits.ue(0); // pic_parameter_set_id
        bits.ue(0); // seq_parameter_set_id
        bits.bit(self.profile != VideoProfile::H264Baseline);
        bits.bit(false); // bottom_field_pic_order_in_frame_present_flag
        bits.ue(0); // num_slice_groups_minus1
        bits.ue(0); // num_ref_idx_l0_default_active_minus1
        bits.ue(0); // num_ref_idx_l1_default_active_minus1
        bits.bit(false); // weighted_pred_flag
        bits.bits(0, 2); // weighted_bipred_idc
        bits.se(0); // pic_init_qp_minus26
        bits.se(0); // pic_init_qs_minus26
        bits.se(0); // chroma_qp_index_offset
        bits.bit(true); // deblocking_filter_control_present_flag
        bits.bit(false); // constrained_intra_pred_flag
        bits.bit(false); // redundant_pic_cnt_present_flag
        bits.bit(self.profile == VideoProfile::H264High); // transform_8x8_mode_flag
        bits.bit(false); // pic_scaling_matrix_present_flag
        bits.se(0); // second_chroma_qp_index_offset
        bits.rbsp_trailing_bits();
        bits.into_nal(0x68)
    }

    fn packed_slice(&self, keyframe: bool, frame_num: u16, poc: u16) -> PackedHeader {
        let cabac = self.profile != VideoProfile::H264Baseline;
        let idr_pic_id = (self.frame_index / u64::from(self.keyframe_interval)) as u16;
        let mut bits = BitWriter::default();
        bits.ue(0); // first_mb_in_slice
        bits.ue(if keyframe { 2 } else { 0 }); // I or P slice_type
        bits.ue(0); // pic_parameter_set_id
        bits.bits(u32::from(frame_num), 8);
        if keyframe {
            bits.ue(u32::from(idr_pic_id));
        }
        bits.bits(u32::from(poc), 8);
        if !keyframe {
            bits.bit(false); // num_ref_idx_active_override_flag
            bits.bit(false); // ref_pic_list_reordering_flag_l0
        }
        if keyframe {
            bits.bit(false); // no_output_of_prior_pics_flag
            bits.bit(false); // long_term_reference_flag
        } else {
            bits.bit(false); // adaptive_ref_pic_marking_mode_flag
        }
        if cabac && !keyframe {
            bits.ue(0); // cabac_init_idc
        }
        bits.se(0); // slice_qp_delta
        bits.ue(0); // disable_deblocking_filter_idc
        bits.se(0); // slice_alpha_c0_offset_div2
        bits.se(0); // slice_beta_offset_div2
        if cabac {
            bits.align(true);
        }
        bits.into_nal(if keyframe { 0x65 } else { 0x41 })
    }

    fn sequence_parameters(&self) -> VaEncSequenceParameterBufferH264 {
        let crop_right = (self.coded_width - self.width) / 2;
        let crop_bottom = (self.coded_height - self.height) / 2;
        let seq_fields = 1 // chroma_format_idc = 1 (4:2:0)
            | (1 << 2) // frame_mbs_only_flag
            | (1 << 5) // direct_8x8_inference_flag
            | (4 << 6) // log2_max_frame_num_minus4
            | (4 << 12); // log2_max_pic_order_cnt_lsb_minus4
        let vui_fields = (1 << 1) | (1 << 13); // timing + fixed frame rate
        VaEncSequenceParameterBufferH264 {
            seq_parameter_set_id: 0,
            level_idc: self.level_idc,
            intra_period: self.keyframe_interval,
            intra_idr_period: self.keyframe_interval,
            ip_period: 1,
            bits_per_second: self.bitrate_bps,
            max_num_ref_frames: 1,
            picture_width_in_mbs: (self.coded_width / 16) as u16,
            picture_height_in_mbs: (self.coded_height / 16) as u16,
            seq_fields,
            frame_cropping_flag: u8::from(crop_right != 0 || crop_bottom != 0),
            frame_crop_right_offset: crop_right,
            frame_crop_bottom_offset: crop_bottom,
            vui_parameters_present_flag: 1,
            vui_fields,
            num_units_in_tick: self.frame_rate.denominator,
            time_scale: self.frame_rate.numerator.saturating_mul(2),
            ..VaEncSequenceParameterBufferH264::default()
        }
    }

    fn picture_parameters(
        &self,
        coded: u32,
        current: VaPictureH264,
        previous: Option<(u32, u32, u16)>,
        keyframe: bool,
        frame_num: u16,
    ) -> VaEncPictureParameterBufferH264 {
        let mut references = [invalid_picture_h264(); 16];
        if let Some((surface, previous_frame_num, previous_poc)) = previous {
            references[0] = reference_picture_h264(surface, previous_frame_num, previous_poc);
        }
        let mut pic_fields = (1 << 1) | (1 << 9); // reference + deblocking control
        if keyframe {
            pic_fields |= 1; // idr_pic_flag
        }
        if self.profile != VideoProfile::H264Baseline {
            pic_fields |= 1 << 3; // CABAC follows the two-bit reference flag
        }
        if self.profile == VideoProfile::H264High {
            pic_fields |= 1 << 8; // transform_8x8_mode_flag
        }
        VaEncPictureParameterBufferH264 {
            curr_pic: current,
            reference_frames: references,
            coded_buf: coded,
            pic_parameter_set_id: 0,
            seq_parameter_set_id: 0,
            frame_num,
            pic_init_qp: 26,
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            pic_fields,
            ..VaEncPictureParameterBufferH264::default()
        }
    }

    fn slice_parameters(
        &self,
        previous: Option<(u32, u32, u16)>,
        keyframe: bool,
        poc: u16,
    ) -> VaEncSliceParameterBufferH264 {
        let mut list0 = [invalid_picture_h264(); 32];
        if let Some((surface, previous_frame_num, previous_poc)) = previous {
            list0[0] = reference_picture_h264(surface, previous_frame_num, previous_poc);
        }
        VaEncSliceParameterBufferH264 {
            macroblock_address: 0,
            num_macroblocks: (self.coded_width / 16) * (self.coded_height / 16),
            macroblock_info: VA_INVALID_ID,
            slice_type: if keyframe { 2 } else { 0 },
            pic_parameter_set_id: 0,
            idr_pic_id: if keyframe {
                (self.frame_index / u64::from(self.keyframe_interval)) as u16
            } else {
                0
            },
            pic_order_cnt_lsb: poc,
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            ref_pic_list0: list0,
            ref_pic_list1: [invalid_picture_h264(); 32],
            disable_deblocking_filter_idc: 0,
            ..VaEncSliceParameterBufferH264::default()
        }
    }
}

impl EncoderSession for VaapiSession {
    fn backend(&self) -> EncoderBackendKind {
        EncoderBackendKind::Vaapi
    }

    fn encode_video(&mut self, frame: &VideoFrame) -> Result<Vec<EncodedPacket>, EncoderError> {
        self.encode(frame)
    }

    fn encode_audio(
        &mut self,
        _audio: &crate::AudioBuffer,
    ) -> Result<Vec<EncodedPacket>, EncoderError> {
        Err(EncoderError::InvalidConfig(
            "VA-API H.264 session does not encode audio".into(),
        ))
    }

    fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncoderError> {
        // Every encode waits for and returns its own coded buffer. There is no
        // delayed queue to drain, so repeated flushes cannot duplicate packets.
        Ok(Vec::new())
    }
}

impl Drop for VaapiSession {
    fn drop(&mut self) {
        if let Some(image) = self.image.take() {
            // SAFETY: the image was created on this display and is no longer used.
            unsafe {
                let _ = (self.display.api.destroy_image)(self.display.handle, image.image_id);
            }
        }
        if self.context != VA_INVALID_ID {
            // SAFETY: context destruction precedes surface destruction as required.
            unsafe {
                let _ = (self.display.api.destroy_context)(self.display.handle, self.context);
            }
            self.context = VA_INVALID_ID;
        }
        let mut valid_surfaces: Vec<_> = self
            .surfaces
            .drain(..)
            .filter(|surface| *surface != VA_INVALID_ID)
            .collect();
        if !valid_surfaces.is_empty() {
            // SAFETY: the context no longer references these live surface IDs.
            unsafe {
                let _ = (self.display.api.destroy_surfaces)(
                    self.display.handle,
                    valid_surfaces.as_mut_ptr(),
                    valid_surfaces.len() as c_int,
                );
            }
        }
        if self.config != VA_INVALID_ID {
            // SAFETY: the configuration is destroyed after its context.
            unsafe {
                let _ = (self.display.api.destroy_config)(self.display.handle, self.config);
            }
            self.config = VA_INVALID_ID;
        }
    }
}

struct BufferGuard<'a> {
    display: &'a VaDisplay,
    ids: Vec<u32>,
}

impl<'a> BufferGuard<'a> {
    fn new(display: &'a VaDisplay) -> Self {
        Self {
            display,
            ids: Vec::new(),
        }
    }

    fn create_empty(
        &mut self,
        context: u32,
        type_: c_int,
        size: u32,
        name: &str,
    ) -> Result<u32, EncoderError> {
        let mut id = VA_INVALID_ID;
        // SAFETY: output ID is valid; null data requests an uninitialized buffer.
        let status = unsafe {
            (self.display.api.create_buffer)(
                self.display.handle,
                context,
                type_,
                size,
                1,
                ptr::null_mut(),
                &mut id,
            )
        };
        self.display
            .check(&format!("vaCreateBuffer({name})"), status)?;
        self.ids.push(id);
        Ok(id)
    }

    fn create_typed<T>(
        &mut self,
        context: u32,
        type_: c_int,
        value: &T,
        name: &str,
    ) -> Result<u32, EncoderError> {
        let size = u32::try_from(size_of::<T>()).map_err(|_| {
            EncoderError::Backend(format!("{name} exceeds VA-API buffer size limits"))
        })?;
        let mut id = VA_INVALID_ID;
        // SAFETY: value points to size_of::<T>() initialized bytes. libva copies
        // the data before returning; its historical ABI declares void*, not const.
        let status = unsafe {
            (self.display.api.create_buffer)(
                self.display.handle,
                context,
                type_,
                size,
                1,
                (value as *const T).cast_mut().cast::<c_void>(),
                &mut id,
            )
        };
        self.display
            .check(&format!("vaCreateBuffer({name})"), status)?;
        self.ids.push(id);
        Ok(id)
    }

    fn create_data(
        &mut self,
        context: u32,
        type_: c_int,
        data: &[u8],
        name: &str,
    ) -> Result<u32, EncoderError> {
        let size = u32::try_from(data.len()).map_err(|_| {
            EncoderError::Backend(format!("{name} exceeds VA-API buffer size limits"))
        })?;
        let mut id = VA_INVALID_ID;
        // SAFETY: the byte slice contains exactly `size` readable bytes and the
        // output ID is valid. libva copies the data before returning.
        let status = unsafe {
            (self.display.api.create_buffer)(
                self.display.handle,
                context,
                type_,
                size,
                1,
                data.as_ptr().cast_mut().cast::<c_void>(),
                &mut id,
            )
        };
        self.display
            .check(&format!("vaCreateBuffer({name})"), status)?;
        self.ids.push(id);
        Ok(id)
    }

    fn create_packed_header(
        &mut self,
        context: u32,
        header_type: u32,
        header: &PackedHeader,
        name: &str,
    ) -> Result<(u32, u32), EncoderError> {
        let parameters = VaEncPackedHeaderParameterBuffer {
            type_: header_type,
            bit_length: header.bit_length,
            has_emulation_bytes: 1,
            ..VaEncPackedHeaderParameterBuffer::default()
        };
        let parameter_id = self.create_typed(
            context,
            VA_ENC_PACKED_HEADER_PARAMETER_BUFFER_TYPE,
            &parameters,
            name,
        )?;
        let data_id = self.create_data(
            context,
            VA_ENC_PACKED_HEADER_DATA_BUFFER_TYPE,
            &header.data,
            name,
        )?;
        Ok((parameter_id, data_id))
    }
}

impl Drop for BufferGuard<'_> {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            // SAFETY: each ID was created on this display/context and is destroyed
            // after EndPicture (or during error unwinding before returning).
            unsafe {
                let _ = (self.display.api.destroy_buffer)(self.display.handle, id);
            }
        }
    }
}

fn picture_h264(surface: u32, frame_idx: u32, poc: u16) -> VaPictureH264 {
    VaPictureH264 {
        picture_id: surface,
        frame_idx,
        top_field_order_cnt: i32::from(poc),
        bottom_field_order_cnt: i32::from(poc),
        ..VaPictureH264::default()
    }
}

fn reference_picture_h264(surface: u32, frame_idx: u32, poc: u16) -> VaPictureH264 {
    VaPictureH264 {
        flags: VA_PICTURE_H264_SHORT_TERM_REFERENCE,
        ..picture_h264(surface, frame_idx, poc)
    }
}

fn invalid_picture_h264() -> VaPictureH264 {
    VaPictureH264 {
        picture_id: VA_INVALID_ID,
        flags: VA_PICTURE_H264_INVALID,
        ..VaPictureH264::default()
    }
}

fn align_16(value: u32) -> Result<u32, EncoderError> {
    value
        .checked_add(15)
        .map(|value| value & !15)
        .ok_or_else(|| EncoderError::InvalidConfig("video dimension overflow".into()))
}

fn reduced_frame_rate(rate: FrameRate) -> Result<FrameRate, EncoderError> {
    if rate.numerator == 0 || rate.denominator == 0 {
        return Err(EncoderError::InvalidConfig(
            "VA-API frame rate must be non-zero".into(),
        ));
    }
    fn gcd(mut left: u32, mut right: u32) -> u32 {
        while right != 0 {
            let remainder = left % right;
            left = right;
            right = remainder;
        }
        left.max(1)
    }
    let divisor = gcd(rate.numerator, rate.denominator);
    let mut numerator = rate.numerator / divisor;
    let mut denominator = rate.denominator / divisor;
    while numerator > u32::from(u16::MAX) || denominator > u32::from(u16::MAX) {
        numerator = numerator / 2 + numerator % 2;
        denominator = denominator / 2 + denominator % 2;
        if numerator == 0 || denominator == 0 {
            return Err(EncoderError::InvalidConfig(
                "frame rate cannot be represented by VA-API".into(),
            ));
        }
    }
    Ok(FrameRate {
        numerator,
        denominator,
    })
}

fn coded_buffer_size(width: u32, height: u32) -> Result<u32, EncoderError> {
    width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(2))
        .and_then(|size| size.checked_add(65_536))
        .ok_or_else(|| EncoderError::InvalidConfig("coded buffer size overflow".into()))
}

fn frame_duration(frame: &VideoFrame, rate: FrameRate) -> u64 {
    let numerator = u128::from(rate.denominator) * u128::from(frame.timebase_den);
    let denominator = u128::from(rate.numerator) * u128::from(frame.timebase_num);
    if denominator == 0 {
        return 0;
    }
    ((numerator + denominator / 2) / denominator)
        .max(1)
        .min(u128::from(u64::MAX)) as u64
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    current: u8,
    used: u8,
    bit_length: usize,
}

impl BitWriter {
    fn bit(&mut self, value: bool) {
        self.current = (self.current << 1) | u8::from(value);
        self.used += 1;
        self.bit_length += 1;
        if self.used == 8 {
            self.bytes.push(self.current);
            self.current = 0;
            self.used = 0;
        }
    }

    fn bits(&mut self, value: u32, count: usize) {
        debug_assert!(count <= 32);
        for shift in (0..count).rev() {
            self.bit(value & (1 << shift) != 0);
        }
    }

    fn ue(&mut self, value: u32) {
        let code = value
            .checked_add(1)
            .expect("H.264 unsigned Exp-Golomb value overflow");
        let width = (32 - code.leading_zeros()) as usize;
        for _ in 1..width {
            self.bit(false);
        }
        self.bits(code, width);
    }

    fn se(&mut self, value: i32) {
        self.ue(if value <= 0 {
            value.unsigned_abs().saturating_mul(2)
        } else {
            (value as u32).saturating_mul(2).saturating_sub(1)
        });
    }

    fn align(&mut self, value: bool) {
        while self.used != 0 {
            self.bit(value);
        }
    }

    fn rbsp_trailing_bits(&mut self) {
        self.bit(true);
        self.align(false);
    }

    fn into_nal(mut self, header: u8) -> PackedHeader {
        let raw_bit_length = self.bit_length;
        if self.used != 0 {
            self.current <<= 8 - self.used;
            self.bytes.push(self.current);
        }
        let (escaped, inserted) = escape_rbsp_bytes(&self.bytes);
        let mut data = Vec::with_capacity(5 + escaped.len());
        data.extend_from_slice(&[0, 0, 0, 1, header]);
        data.extend_from_slice(&escaped);
        let bit_length = 40 + raw_bit_length + inserted * 8;
        PackedHeader {
            data,
            bit_length: bit_length as u32,
        }
    }
}

fn escape_rbsp_bytes(payload: &[u8]) -> (Vec<u8>, usize) {
    let mut output = Vec::with_capacity(payload.len());
    let mut zeros = 0_u8;
    let mut inserted = 0_usize;
    for byte in payload {
        if zeros >= 2 && *byte <= 3 {
            output.push(3);
            inserted += 1;
            zeros = 0;
        }
        output.push(*byte);
        if *byte == 0 {
            zeros = zeros.saturating_add(1);
        } else {
            zeros = 0;
        }
    }
    (output, inserted)
}

fn read_coded_buffer(display: &VaDisplay, id: u32) -> Result<Vec<u8>, EncoderError> {
    let mut mapped = ptr::null_mut();
    // SAFETY: the coded buffer is live and synchronized.
    let status = unsafe { (display.api.map_buffer)(display.handle, id, &mut mapped) };
    display.check("vaMapBuffer(coded H264)", status)?;
    if mapped.is_null() {
        return Err(EncoderError::Backend(
            "vaMapBuffer returned null for coded H264 output".into(),
        ));
    }
    // SAFETY: mapped points to a VAEncCodedBufferType segment list until unmap.
    let read_result = unsafe { copy_coded_segments(mapped) };
    // SAFETY: the buffer was mapped exactly once above.
    let unmap_status = unsafe { (display.api.unmap_buffer)(display.handle, id) };
    let data = read_result?;
    display.check("vaUnmapBuffer(coded H264)", unmap_status)?;
    if data.is_empty() {
        return Err(EncoderError::Backend(
            "VA-API produced an empty H264 coded buffer".into(),
        ));
    }
    Ok(data)
}

unsafe fn copy_coded_segments(mapped: *mut c_void) -> Result<Vec<u8>, EncoderError> {
    let mut segment = mapped.cast::<VaCodedBufferSegment>();
    let mut output = Vec::new();
    for _ in 0..64 {
        if segment.is_null() {
            return Ok(output);
        }
        // SAFETY: each non-null segment belongs to the live mapped list.
        let current = unsafe { &*segment };
        if current.status & VA_CODED_BUF_STATUS_BAD_BITSTREAM != 0 {
            return Err(EncoderError::Backend(
                "VA-API marked the coded H264 segment as corrupt".into(),
            ));
        }
        if current.size != 0 {
            if current.buf.is_null() || current.bit_offset != 0 {
                return Err(EncoderError::Backend(format!(
                    "unsupported VA-API coded segment layout (null={}, bit_offset={})",
                    current.buf.is_null(),
                    current.bit_offset
                )));
            }
            // SAFETY: the driver supplies `size` readable bytes for this segment.
            let bytes = unsafe {
                std::slice::from_raw_parts(current.buf.cast::<u8>(), current.size as usize)
            };
            output.extend_from_slice(bytes);
        }
        segment = current.next.cast::<VaCodedBufferSegment>();
    }
    Err(EncoderError::Backend(
        "VA-API coded segment list exceeded 64 entries or contains a cycle".into(),
    ))
}

fn frame_to_nv12(
    frame: &VideoFrame,
    expected_width: u32,
    expected_height: u32,
) -> Result<Vec<u8>, EncoderError> {
    if frame.width != expected_width || frame.height != expected_height {
        return Err(EncoderError::InvalidConfig(format!(
            "input frame is {}x{}, expected {}x{}",
            frame.width, frame.height, expected_width, expected_height
        )));
    }
    if frame.width < 2
        || frame.height < 2
        || !frame.width.is_multiple_of(2)
        || !frame.height.is_multiple_of(2)
    {
        return Err(EncoderError::InvalidConfig(
            "NV12 conversion requires even, non-zero dimensions".into(),
        ));
    }
    let width = frame.width as usize;
    let height = frame.height as usize;
    let y_size = width
        .checked_mul(height)
        .ok_or_else(|| EncoderError::InvalidConfig("NV12 size overflow".into()))?;
    let uv_size = width
        .checked_mul(height / 2)
        .ok_or_else(|| EncoderError::InvalidConfig("NV12 chroma size overflow".into()))?;
    let mut output = vec![0_u8; y_size + uv_size];
    match frame.format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
            let row_bytes = width
                .checked_mul(4)
                .ok_or_else(|| EncoderError::InvalidConfig("RGBA stride overflow".into()))?;
            if frame.stride < row_bytes {
                return Err(EncoderError::InvalidConfig(format!(
                    "RGBA/BGRA stride {} is smaller than {row_bytes}",
                    frame.stride
                )));
            }
            let needed = (height - 1)
                .checked_mul(frame.stride)
                .and_then(|offset| offset.checked_add(row_bytes))
                .ok_or_else(|| EncoderError::InvalidConfig("RGBA buffer size overflow".into()))?;
            if frame.data.len() < needed {
                return Err(EncoderError::InvalidConfig(format!(
                    "RGBA/BGRA buffer has {} bytes, needs at least {needed}",
                    frame.data.len()
                )));
            }
            rgba_to_nv12(frame, &mut output);
        }
        PixelFormat::Nv12 => {
            if frame.stride < width {
                return Err(EncoderError::InvalidConfig(format!(
                    "NV12 stride {} is smaller than width {width}",
                    frame.stride
                )));
            }
            let y_plane = frame.stride.checked_mul(height).ok_or_else(|| {
                EncoderError::InvalidConfig("NV12 luma plane size overflow".into())
            })?;
            let chroma_height = height / 2;
            let needed = y_plane
                .checked_add((chroma_height - 1).saturating_mul(frame.stride))
                .and_then(|offset| offset.checked_add(width))
                .ok_or_else(|| EncoderError::InvalidConfig("NV12 buffer size overflow".into()))?;
            if frame.data.len() < needed {
                return Err(EncoderError::InvalidConfig(format!(
                    "NV12 buffer has {} bytes, needs at least {needed}",
                    frame.data.len()
                )));
            }
            for row in 0..height {
                let source = row * frame.stride;
                output[row * width..(row + 1) * width]
                    .copy_from_slice(&frame.data[source..source + width]);
            }
            for row in 0..chroma_height {
                let source = y_plane + row * frame.stride;
                let destination = y_size + row * width;
                output[destination..destination + width]
                    .copy_from_slice(&frame.data[source..source + width]);
            }
        }
        PixelFormat::Yuv420p => {
            copy_yuv420p_to_nv12(frame, &mut output)?;
        }
    }
    Ok(output)
}

// TODO(opt-hw): AVX2 and NEON BT.709 RGBA/BGRA -> NV12 kernels are implemented
// with scalar equivalence tests. Evaluate DMA-BUF import into VA-API surfaces
// to remove the remaining PipeWire copy and CPU conversion/upload entirely.
fn rgba_to_nv12(frame: &VideoFrame, output: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 includes the required SSE/SSSE3/SSE4.1 instructions.
        unsafe { rgba_to_nv12_avx2(frame, output) };
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("neon") {
        // SAFETY: the runtime check gates all NEON loads and arithmetic.
        unsafe { rgba_to_nv12_neon(frame, output) };
        return;
    }
    rgba_to_nv12_portable(frame, output);
}

fn rgba_to_nv12_portable(frame: &VideoFrame, output: &mut [u8]) {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let bgra = frame.format == PixelFormat::Bgra8;
    for y in 0..height {
        for x in 0..width {
            let offset = y * frame.stride + x * 4;
            let pixel = &frame.data[offset..offset + 4];
            let (red, green, blue) = if bgra {
                (pixel[2], pixel[1], pixel[0])
            } else {
                (pixel[0], pixel[1], pixel[2])
            };
            output[y * width + x] = rgb_to_y(red, green, blue);
        }
    }
    let uv_offset = width * height;
    for y in 0..height / 2 {
        for x in 0..width / 2 {
            let mut red = 0_u32;
            let mut green = 0_u32;
            let mut blue = 0_u32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let offset = (y * 2 + dy) * frame.stride + (x * 2 + dx) * 4;
                    let pixel = &frame.data[offset..offset + 4];
                    if bgra {
                        blue += u32::from(pixel[0]);
                        green += u32::from(pixel[1]);
                        red += u32::from(pixel[2]);
                    } else {
                        red += u32::from(pixel[0]);
                        green += u32::from(pixel[1]);
                        blue += u32::from(pixel[2]);
                    }
                }
            }
            let offset = uv_offset + y * width + x * 2;
            output[offset] = rgb_to_u_sum(red, green, blue);
            output[offset + 1] = rgb_to_v_sum(red, green, blue);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
struct Rgb8 {
    red: std::arch::x86_64::__m128i,
    green: std::arch::x86_64::__m128i,
    blue: std::arch::x86_64::__m128i,
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn rgb_channel8(
    low: std::arch::x86_64::__m128i,
    high: std::arch::x86_64::__m128i,
    offset: i8,
) -> std::arch::x86_64::__m128i {
    use std::arch::x86_64::*;
    let mask = _mm_setr_epi8(
        offset,
        offset + 4,
        offset + 8,
        offset + 12,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
    );
    _mm_unpacklo_epi32(_mm_shuffle_epi8(low, mask), _mm_shuffle_epi8(high, mask))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn load_rgb8(pointer: *const u8, bgra: bool) -> Rgb8 {
    use std::arch::x86_64::*;
    unsafe {
        let low = _mm_loadu_si128(pointer.cast());
        let high = _mm_loadu_si128(pointer.add(16).cast());
        let red_offset = if bgra { 2 } else { 0 };
        let blue_offset = if bgra { 0 } else { 2 };
        Rgb8 {
            red: rgb_channel8(low, high, red_offset),
            green: rgb_channel8(low, high, 1),
            blue: rgb_channel8(low, high, blue_offset),
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn rgb8_words(bytes: std::arch::x86_64::__m128i) -> std::arch::x86_64::__m256i {
    std::arch::x86_64::_mm256_cvtepu8_epi32(bytes)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,sse4.1")]
unsafe fn luma8(pixels: Rgb8) -> std::arch::x86_64::__m128i {
    use std::arch::x86_64::*;
    unsafe {
        let red = rgb8_words(pixels.red);
        let green = rgb8_words(pixels.green);
        let blue = rgb8_words(pixels.blue);
        let mut value = _mm256_add_epi32(
            _mm256_mullo_epi32(red, _mm256_set1_epi32(47)),
            _mm256_mullo_epi32(green, _mm256_set1_epi32(157)),
        );
        value = _mm256_add_epi32(value, _mm256_mullo_epi32(blue, _mm256_set1_epi32(16)));
        value = _mm256_add_epi32(value, _mm256_set1_epi32(128 + 16 * 256));
        value = _mm256_srai_epi32(value, 8);
        value = _mm256_max_epi32(value, _mm256_set1_epi32(16));
        value = _mm256_min_epi32(value, _mm256_set1_epi32(235));
        let words = _mm_packs_epi32(
            _mm256_castsi256_si128(value),
            _mm256_extracti128_si256(value, 1),
        );
        _mm_packus_epi16(words, words)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,sse4.1")]
unsafe fn pair_sums4(values: std::arch::x86_64::__m128i) -> std::arch::x86_64::__m128i {
    use std::arch::x86_64::*;
    let sums = _mm_add_epi32(values, _mm_shuffle_epi32(values, 0xb1));
    _mm_unpacklo_epi32(sums, _mm_srli_si128(sums, 8))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,sse4.1")]
unsafe fn pair_sums8(values: std::arch::x86_64::__m256i) -> std::arch::x86_64::__m128i {
    use std::arch::x86_64::*;
    unsafe {
        _mm_unpacklo_epi64(
            pair_sums4(_mm256_castsi256_si128(values)),
            pair_sums4(_mm256_extracti128_si256(values, 1)),
        )
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,sse4.1")]
unsafe fn chroma4(
    top: Rgb8,
    bottom: Rgb8,
) -> (std::arch::x86_64::__m128i, std::arch::x86_64::__m128i) {
    use std::arch::x86_64::*;
    unsafe {
        let red = _mm_add_epi32(
            pair_sums8(rgb8_words(top.red)),
            pair_sums8(rgb8_words(bottom.red)),
        );
        let green = _mm_add_epi32(
            pair_sums8(rgb8_words(top.green)),
            pair_sums8(rgb8_words(bottom.green)),
        );
        let blue = _mm_add_epi32(
            pair_sums8(rgb8_words(top.blue)),
            pair_sums8(rgb8_words(bottom.blue)),
        );
        let offset = _mm_set1_epi32(128 * 1024 + 512);
        let u = _mm_add_epi32(
            _mm_add_epi32(
                _mm_mullo_epi32(red, _mm_set1_epi32(-29)),
                _mm_mullo_epi32(green, _mm_set1_epi32(-99)),
            ),
            _mm_add_epi32(_mm_mullo_epi32(blue, _mm_set1_epi32(128)), offset),
        );
        let v = _mm_add_epi32(
            _mm_add_epi32(
                _mm_mullo_epi32(red, _mm_set1_epi32(128)),
                _mm_mullo_epi32(green, _mm_set1_epi32(-107)),
            ),
            _mm_add_epi32(_mm_mullo_epi32(blue, _mm_set1_epi32(-21)), offset),
        );
        let pack = |value| {
            let value = _mm_srai_epi32(value, 10);
            let value = _mm_max_epi32(value, _mm_set1_epi32(16));
            let value = _mm_min_epi32(value, _mm_set1_epi32(240));
            let words = _mm_packs_epi32(value, value);
            _mm_packus_epi16(words, words)
        };
        (pack(u), pack(v))
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,ssse3,sse4.1")]
unsafe fn rgba_to_nv12_avx2(frame: &VideoFrame, output: &mut [u8]) {
    use std::arch::x86_64::*;
    let width = frame.width as usize;
    let height = frame.height as usize;
    let bgra = frame.format == PixelFormat::Bgra8;
    unsafe {
        for y in 0..height {
            let mut x = 0;
            while x + 8 <= width {
                let pixels = load_rgb8(frame.data.as_ptr().add(y * frame.stride + x * 4), bgra);
                _mm_storel_epi64(output.as_mut_ptr().add(y * width + x).cast(), luma8(pixels));
                x += 8;
            }
            while x < width {
                let offset = y * frame.stride + x * 4;
                let pixel = &frame.data[offset..offset + 4];
                let (red, green, blue) = if bgra {
                    (pixel[2], pixel[1], pixel[0])
                } else {
                    (pixel[0], pixel[1], pixel[2])
                };
                output[y * width + x] = rgb_to_y(red, green, blue);
                x += 1;
            }
        }
        let uv_offset = width * height;
        for y in 0..height / 2 {
            let mut x = 0;
            while x + 8 <= width {
                let top = load_rgb8(
                    frame.data.as_ptr().add((y * 2) * frame.stride + x * 4),
                    bgra,
                );
                let bottom = load_rgb8(
                    frame.data.as_ptr().add((y * 2 + 1) * frame.stride + x * 4),
                    bgra,
                );
                let (u, v) = chroma4(top, bottom);
                _mm_storel_epi64(
                    output.as_mut_ptr().add(uv_offset + y * width + x).cast(),
                    _mm_unpacklo_epi8(u, v),
                );
                x += 8;
            }
            while x < width {
                let mut red = 0_u32;
                let mut green = 0_u32;
                let mut blue = 0_u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let offset = (y * 2 + dy) * frame.stride + (x + dx) * 4;
                        let pixel = &frame.data[offset..offset + 4];
                        if bgra {
                            blue += u32::from(pixel[0]);
                            green += u32::from(pixel[1]);
                            red += u32::from(pixel[2]);
                        } else {
                            red += u32::from(pixel[0]);
                            green += u32::from(pixel[1]);
                            blue += u32::from(pixel[2]);
                        }
                    }
                }
                let offset = uv_offset + y * width + x;
                output[offset] = rgb_to_u_sum(red, green, blue);
                output[offset + 1] = rgb_to_v_sum(red, green, blue);
                x += 2;
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn rgba_to_nv12_neon(frame: &VideoFrame, output: &mut [u8]) {
    use std::arch::aarch64::*;
    let width = frame.width as usize;
    let height = frame.height as usize;
    let bgra = frame.format == PixelFormat::Bgra8;
    unsafe {
        for y in 0..height {
            let mut x = 0;
            while x + 16 <= width {
                let pixels = vld4q_u8(frame.data.as_ptr().add(y * frame.stride + x * 4));
                let (red, green, blue) = if bgra {
                    (pixels.2, pixels.1, pixels.0)
                } else {
                    (pixels.0, pixels.1, pixels.2)
                };
                let mut y_low = vmull_u8(vget_low_u8(red), vdup_n_u8(47));
                let mut y_high = vmull_u8(vget_high_u8(red), vdup_n_u8(47));
                y_low = vmlal_u8(y_low, vget_low_u8(green), vdup_n_u8(157));
                y_high = vmlal_u8(y_high, vget_high_u8(green), vdup_n_u8(157));
                y_low = vmlal_u8(y_low, vget_low_u8(blue), vdup_n_u8(16));
                y_high = vmlal_u8(y_high, vget_high_u8(blue), vdup_n_u8(16));
                let offset = vdupq_n_u16(128 + 16 * 256);
                let y_low = vshrq_n_u16(vaddq_u16(y_low, offset), 8);
                let y_high = vshrq_n_u16(vaddq_u16(y_high, offset), 8);
                let y_low = vminq_u16(vmaxq_u16(y_low, vdupq_n_u16(16)), vdupq_n_u16(235));
                let y_high = vminq_u16(vmaxq_u16(y_high, vdupq_n_u16(16)), vdupq_n_u16(235));
                vst1q_u8(
                    output.as_mut_ptr().add(y * width + x),
                    vcombine_u8(vmovn_u16(y_low), vmovn_u16(y_high)),
                );
                x += 16;
            }
            while x < width {
                let offset = y * frame.stride + x * 4;
                let pixel = &frame.data[offset..offset + 4];
                let (red, green, blue) = if bgra {
                    (pixel[2], pixel[1], pixel[0])
                } else {
                    (pixel[0], pixel[1], pixel[2])
                };
                output[y * width + x] = rgb_to_y(red, green, blue);
                x += 1;
            }
        }
        let uv_offset = width * height;
        for y in 0..height / 2 {
            let mut x = 0;
            while x + 16 <= width {
                let top = vld4q_u8(frame.data.as_ptr().add((y * 2) * frame.stride + x * 4));
                let bottom = vld4q_u8(frame.data.as_ptr().add((y * 2 + 1) * frame.stride + x * 4));
                let (top_red, top_green, top_blue) = if bgra {
                    (top.2, top.1, top.0)
                } else {
                    (top.0, top.1, top.2)
                };
                let (bottom_red, bottom_green, bottom_blue) = if bgra {
                    (bottom.2, bottom.1, bottom.0)
                } else {
                    (bottom.0, bottom.1, bottom.2)
                };
                let red = vaddq_u16(vpaddlq_u8(top_red), vpaddlq_u8(bottom_red));
                let green = vaddq_u16(vpaddlq_u8(top_green), vpaddlq_u8(bottom_green));
                let blue = vaddq_u16(vpaddlq_u8(top_blue), vpaddlq_u8(bottom_blue));
                let mut u_bytes = [0_u8; 8];
                let mut v_bytes = [0_u8; 8];
                for (half, (red, green, blue)) in [
                    (
                        vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(red))),
                        vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(green))),
                        vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(blue))),
                    ),
                    (
                        vreinterpretq_s32_u32(vmovl_u16(vget_high_u16(red))),
                        vreinterpretq_s32_u32(vmovl_u16(vget_high_u16(green))),
                        vreinterpretq_s32_u32(vmovl_u16(vget_high_u16(blue))),
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let offset = vdupq_n_s32(128 * 1024 + 512);
                    let u = vaddq_s32(
                        vaddq_s32(vmulq_n_s32(red, -29), vmulq_n_s32(green, -99)),
                        vaddq_s32(vmulq_n_s32(blue, 128), offset),
                    );
                    let v = vaddq_s32(
                        vaddq_s32(vmulq_n_s32(red, 128), vmulq_n_s32(green, -107)),
                        vaddq_s32(vmulq_n_s32(blue, -21), offset),
                    );
                    let pack = |value| {
                        let value = vshrq_n_s32(value, 10);
                        let value = vmaxq_s32(value, vdupq_n_s32(16));
                        let value = vminq_s32(value, vdupq_n_s32(240));
                        vmovn_s32(value)
                    };
                    let u = vmovn_u16(vcombine_u16(vreinterpret_u16_s16(pack(u)), vdup_n_u16(0)));
                    let v = vmovn_u16(vcombine_u16(vreinterpret_u16_s16(pack(v)), vdup_n_u16(0)));
                    let mut u_part = [0_u8; 8];
                    let mut v_part = [0_u8; 8];
                    vst1_u8(u_part.as_mut_ptr(), u);
                    vst1_u8(v_part.as_mut_ptr(), v);
                    let start = half * 4;
                    u_bytes[start..start + 4].copy_from_slice(&u_part[..4]);
                    v_bytes[start..start + 4].copy_from_slice(&v_part[..4]);
                }
                for index in 0..8 {
                    output[uv_offset + y * width + x + index * 2] = u_bytes[index];
                    output[uv_offset + y * width + x + index * 2 + 1] = v_bytes[index];
                }
                x += 16;
            }
            while x < width {
                let mut red = 0_u32;
                let mut green = 0_u32;
                let mut blue = 0_u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let offset = (y * 2 + dy) * frame.stride + (x + dx) * 4;
                        let pixel = &frame.data[offset..offset + 4];
                        if bgra {
                            blue += u32::from(pixel[0]);
                            green += u32::from(pixel[1]);
                            red += u32::from(pixel[2]);
                        } else {
                            red += u32::from(pixel[0]);
                            green += u32::from(pixel[1]);
                            blue += u32::from(pixel[2]);
                        }
                    }
                }
                let offset = uv_offset + y * width + x;
                output[offset] = rgb_to_u_sum(red, green, blue);
                output[offset + 1] = rgb_to_v_sum(red, green, blue);
                x += 2;
            }
        }
    }
}

fn rgb_to_y(red: u8, green: u8, blue: u8) -> u8 {
    // BT.709 studio-range Y, fixed point with 8 fractional bits.
    let value = 47 * i32::from(red) + 157 * i32::from(green) + 16 * i32::from(blue);
    (16 + ((value + 128) >> 8)).clamp(16, 235) as u8
}

fn rgb_to_u_sum(red: u32, green: u32, blue: u32) -> u8 {
    // The four-pixel sums are divided by 4 * 256 = 1024.
    let value = -29 * red as i32 - 99 * green as i32 + 128 * blue as i32;
    (128 + ((value + 512) >> 10)).clamp(16, 240) as u8
}

fn rgb_to_v_sum(red: u32, green: u32, blue: u32) -> u8 {
    let value = 128 * red as i32 - 107 * green as i32 - 21 * blue as i32;
    (128 + ((value + 512) >> 10)).clamp(16, 240) as u8
}

fn copy_yuv420p_to_nv12(frame: &VideoFrame, output: &mut [u8]) -> Result<(), EncoderError> {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let chroma_width = width / 2;
    let chroma_height = height / 2;
    if frame.stride < width {
        return Err(EncoderError::InvalidConfig(format!(
            "YUV420p stride {} is smaller than width {width}",
            frame.stride
        )));
    }
    let y_plane = frame
        .stride
        .checked_mul(height)
        .ok_or_else(|| EncoderError::InvalidConfig("YUV420p luma size overflow".into()))?;
    let compact_chroma_stride = frame.stride / 2;
    if compact_chroma_stride < chroma_width {
        return Err(EncoderError::InvalidConfig(
            "YUV420p chroma stride is smaller than chroma width".into(),
        ));
    }
    // RawVideoFrame has one stride field. The canonical YUV420p layout uses
    // stride/2 for U and V. An exactly sized three-plane allocation with equal
    // strides is also accepted for interoperability with simple producers.
    let equal_stride_allocation = y_plane
        .checked_add(2 * frame.stride * chroma_height)
        .is_some_and(|size| size == frame.data.len());
    let chroma_stride = if equal_stride_allocation {
        frame.stride
    } else {
        compact_chroma_stride
    };
    let u_plane = chroma_stride
        .checked_mul(chroma_height)
        .ok_or_else(|| EncoderError::InvalidConfig("YUV420p chroma size overflow".into()))?;
    let v_offset = y_plane
        .checked_add(u_plane)
        .ok_or_else(|| EncoderError::InvalidConfig("YUV420p plane offset overflow".into()))?;
    let needed = v_offset
        .checked_add((chroma_height - 1).saturating_mul(chroma_stride))
        .and_then(|offset| offset.checked_add(chroma_width))
        .ok_or_else(|| EncoderError::InvalidConfig("YUV420p buffer size overflow".into()))?;
    if frame.data.len() < needed {
        return Err(EncoderError::InvalidConfig(format!(
            "YUV420p buffer has {} bytes, needs at least {needed}",
            frame.data.len()
        )));
    }
    for row in 0..height {
        let source = row * frame.stride;
        output[row * width..(row + 1) * width].copy_from_slice(&frame.data[source..source + width]);
    }
    let uv_offset = width * height;
    for row in 0..chroma_height {
        let u_offset = y_plane + row * chroma_stride;
        let v_offset = v_offset + row * chroma_stride;
        for column in 0..chroma_width {
            let destination = uv_offset + (row * chroma_width + column) * 2;
            output[destination] = frame.data[u_offset + column];
            output[destination + 1] = frame.data[v_offset + column];
        }
    }
    Ok(())
}

fn validate_image_layout(
    image: &VaImage,
    width: u32,
    height: u32,
    packed_len: usize,
) -> Result<(), EncoderError> {
    let expected = width as usize * height as usize + width as usize * (height as usize / 2);
    if packed_len != expected {
        return Err(EncoderError::InvalidConfig(format!(
            "packed NV12 buffer has {packed_len} bytes, expected {expected}"
        )));
    }
    let coded_width = (width + 15) & !15;
    let coded_height = (height + 15) & !15;
    let data_size = image.data_size as usize;
    for (plane, rows) in [
        (0_usize, coded_height as usize),
        (1, (coded_height / 2) as usize),
    ] {
        let pitch = image.pitches[plane] as usize;
        let offset = image.offsets[plane] as usize;
        if pitch < coded_width as usize {
            return Err(EncoderError::Backend(format!(
                "NV12 image plane {plane} pitch {pitch} is smaller than {coded_width}"
            )));
        }
        let plane_size = pitch
            .checked_mul(rows)
            .ok_or_else(|| EncoderError::Backend("NV12 image plane size overflow".into()))?;
        let end = offset
            .checked_add(plane_size)
            .ok_or_else(|| EncoderError::Backend("NV12 image plane offset overflow".into()))?;
        if end > data_size {
            return Err(EncoderError::Backend(format!(
                "NV12 image plane {plane} ends at {end}, beyond mapped size {data_size}"
            )));
        }
    }
    Ok(())
}

unsafe fn copy_nv12_to_mapped(
    mapped: *mut u8,
    image: &VaImage,
    packed: &[u8],
    width: u32,
    height: u32,
) {
    let width = width as usize;
    let height = height as usize;
    let coded_width = (width + 15) & !15;
    let coded_height = (height + 15) & !15;
    let y_size = width * height;
    for (plane, rows, source_offset, source_rows, fill) in [
        (0_usize, coded_height, 0_usize, height, 16_u8),
        (1, coded_height / 2, y_size, height / 2, 128_u8),
    ] {
        let pitch = image.pitches[plane] as usize;
        // SAFETY: the caller proved this complete plane lies within data_size.
        let plane = unsafe {
            std::slice::from_raw_parts_mut(mapped.add(image.offsets[plane] as usize), pitch * rows)
        };
        plane.fill(fill);
        for row in 0..source_rows {
            plane[row * pitch..row * pitch + width].copy_from_slice(
                &packed[source_offset + row * width..source_offset + (row + 1) * width],
            );
        }
        // Keep the compiler and future edits honest about the coded width: the
        // fill above intentionally covers both right and bottom padding.
        debug_assert!(pitch >= coded_width);
    }
}

struct NalSummary {
    types: Vec<u8>,
    has_idr: bool,
}

fn validate_annexb(
    data: &[u8],
    expected_keyframe: bool,
    profile: VideoProfile,
    width: u32,
    height: u32,
) -> Result<NalSummary, EncoderError> {
    let nals = annexb_nals(data)?;
    let mut summary = NalSummary {
        types: Vec::with_capacity(nals.len()),
        has_idr: false,
    };
    let mut has_sps = false;
    let mut has_pps = false;
    let mut has_non_idr_slice = false;
    for nal in nals {
        let header = nal[0];
        if header & 0x80 != 0 {
            return Err(EncoderError::Backend(
                "H264 NAL has forbidden_zero_bit set".into(),
            ));
        }
        let nal_type = header & 0x1f;
        summary.types.push(nal_type);
        match nal_type {
            1 => {
                validate_slice(&nal[1..], false)?;
                has_non_idr_slice = true;
            }
            5 => {
                if header & 0x60 == 0 {
                    return Err(EncoderError::Backend(
                        "H264 IDR NAL has nal_ref_idc equal to zero".into(),
                    ));
                }
                validate_slice(&nal[1..], true)?;
                summary.has_idr = true;
            }
            7 => {
                validate_sps(&nal[1..], profile, width, height)?;
                has_sps = true;
            }
            8 => {
                validate_pps(&nal[1..])?;
                has_pps = true;
            }
            0 | 13 | 20..=31 => {
                return Err(EncoderError::Backend(format!(
                    "invalid or reserved H264 NAL unit type {nal_type}; packet prefix {:02x?}",
                    &data[..data.len().min(128)]
                )))
            }
            _ => {}
        }
    }
    if summary.has_idr != expected_keyframe {
        return Err(EncoderError::Backend(format!(
            "H264 keyframe mismatch: expected IDR={expected_keyframe}, found IDR={}",
            summary.has_idr
        )));
    }
    if expected_keyframe && !(summary.has_idr && has_sps && has_pps) {
        return Err(EncoderError::Backend(format!(
            "H264 keyframe lacks required real NALs (SPS={has_sps}, PPS={has_pps}, IDR={})",
            summary.has_idr
        )));
    }
    if !expected_keyframe && !has_non_idr_slice {
        return Err(EncoderError::Backend(
            "H264 non-keyframe packet has no non-IDR slice".into(),
        ));
    }
    Ok(summary)
}

fn annexb_nals(data: &[u8]) -> Result<Vec<&[u8]>, EncoderError> {
    let Some(first) = find_start_code(data, 0) else {
        return Err(EncoderError::Backend(
            "H264 output is not Annex-B (no start code)".into(),
        ));
    };
    let (first_start, first_prefix) = first;
    if data[..first_start].iter().any(|byte| *byte != 0) {
        return Err(EncoderError::Backend(
            "non-zero garbage precedes the first H264 Annex-B NAL".into(),
        ));
    }
    let mut result = Vec::new();
    let mut start = first_start;
    let mut prefix = first_prefix;
    loop {
        let header = start + prefix;
        if header >= data.len() {
            return Err(EncoderError::Backend(
                "empty H264 NAL after Annex-B start code".into(),
            ));
        }
        let next = find_start_code(data, header + 1);
        let end = next.map_or(data.len(), |(position, _)| position);
        if end == header {
            return Err(EncoderError::Backend("empty H264 NAL unit".into()));
        }
        result.push(&data[header..end]);
        let Some((next_start, next_prefix)) = next else {
            break;
        };
        start = next_start;
        prefix = next_prefix;
    }
    Ok(result)
}

fn find_start_code(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut index = from;
    while index + 3 <= data.len() {
        if index + 4 <= data.len() && data[index..index + 4] == [0, 0, 0, 1] {
            return Some((index, 4));
        }
        if data[index..index + 3] == [0, 0, 1] {
            return Some((index, 3));
        }
        index += 1;
    }
    None
}

fn rbsp(nal_payload: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(nal_payload.len());
    let mut zero_count = 0_u8;
    for byte in nal_payload {
        if zero_count >= 2 && *byte == 3 {
            zero_count = 0;
            continue;
        }
        output.push(*byte);
        if *byte == 0 {
            zero_count = zero_count.saturating_add(1);
        } else {
            zero_count = 0;
        }
    }
    output
}

struct BitReader {
    data: Vec<u8>,
    position: usize,
}

impl BitReader {
    fn new(nal_payload: &[u8]) -> Self {
        Self {
            data: rbsp(nal_payload),
            position: 0,
        }
    }

    fn remaining(&self) -> usize {
        self.data.len() * 8 - self.position
    }

    fn bit(&mut self) -> Result<u32, EncoderError> {
        self.read(1)
    }

    fn read(&mut self, bits: usize) -> Result<u32, EncoderError> {
        if bits > 32 || bits > self.remaining() {
            return Err(EncoderError::Backend(
                "truncated H264 RBSP bitstream".into(),
            ));
        }
        let mut value = 0_u32;
        for _ in 0..bits {
            let byte = self.data[self.position / 8];
            let shift = 7 - self.position % 8;
            value = (value << 1) | u32::from((byte >> shift) & 1);
            self.position += 1;
        }
        Ok(value)
    }

    fn ue(&mut self) -> Result<u32, EncoderError> {
        let mut leading_zero_bits = 0_usize;
        while self.bit()? == 0 {
            leading_zero_bits += 1;
            if leading_zero_bits > 31 {
                return Err(EncoderError::Backend("invalid H264 Exp-Golomb code".into()));
            }
        }
        if leading_zero_bits == 0 {
            return Ok(0);
        }
        let suffix = self.read(leading_zero_bits)?;
        Ok(((1_u64 << leading_zero_bits) - 1 + u64::from(suffix)) as u32)
    }

    fn se(&mut self) -> Result<i32, EncoderError> {
        let value = self.ue()?;
        let magnitude = (value / 2 + value % 2) as i32;
        Ok(if value.is_multiple_of(2) {
            -magnitude
        } else {
            magnitude
        })
    }
}

fn validate_sps(
    payload: &[u8],
    expected_profile: VideoProfile,
    expected_width: u32,
    expected_height: u32,
) -> Result<(), EncoderError> {
    let mut bits = BitReader::new(payload);
    let profile_idc = bits.read(8)? as u8;
    let expected_profile_idc = match expected_profile {
        VideoProfile::H264Baseline => 66,
        VideoProfile::H264Main => 77,
        VideoProfile::H264High => 100,
        _ => 0,
    };
    if profile_idc != expected_profile_idc {
        return Err(EncoderError::Backend(format!(
            "H264 SPS profile {profile_idc} does not match selected profile {expected_profile_idc}"
        )));
    }
    let _constraint_flags = bits.read(8)?;
    let level_idc = bits.read(8)?;
    if level_idc == 0 || bits.ue()? > 31 {
        return Err(EncoderError::Backend("invalid H264 SPS level or ID".into()));
    }
    let high_profile = matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    );
    let mut chroma_format_idc = 1_u32;
    if high_profile {
        chroma_format_idc = bits.ue()?;
        if chroma_format_idc > 3 {
            return Err(EncoderError::Backend(
                "invalid H264 chroma_format_idc".into(),
            ));
        }
        if chroma_format_idc == 3 {
            let _ = bits.bit()?;
        }
        if bits.ue()? != 0 || bits.ue()? != 0 {
            return Err(EncoderError::Backend("VA-API H264 SPS is not 8-bit".into()));
        }
        let _ = bits.bit()?; // qpprime_y_zero_transform_bypass_flag
        if bits.bit()? != 0 {
            let count = if chroma_format_idc == 3 { 12 } else { 8 };
            for index in 0..count {
                if bits.bit()? != 0 {
                    skip_scaling_list(&mut bits, if index < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    if chroma_format_idc != 1 {
        return Err(EncoderError::Backend(
            "VA-API H264 SPS is not YUV 4:2:0".into(),
        ));
    }
    if bits.ue()? > 12 {
        return Err(EncoderError::Backend(
            "invalid H264 log2_max_frame_num_minus4".into(),
        ));
    }
    match bits.ue()? {
        0 => {
            if bits.ue()? > 12 {
                return Err(EncoderError::Backend(
                    "invalid H264 log2_max_pic_order_cnt_lsb_minus4".into(),
                ));
            }
        }
        1 => {
            let _ = bits.bit()?;
            let _ = bits.se()?;
            let _ = bits.se()?;
            let cycle = bits.ue()?;
            if cycle > 255 {
                return Err(EncoderError::Backend(
                    "invalid H264 POC cycle length".into(),
                ));
            }
            for _ in 0..cycle {
                let _ = bits.se()?;
            }
        }
        2 => {}
        _ => {
            return Err(EncoderError::Backend(
                "invalid H264 pic_order_cnt_type".into(),
            ))
        }
    }
    let _max_num_ref_frames = bits.ue()?;
    let _gaps_in_frame_num = bits.bit()?;
    let width_mbs = bits
        .ue()?
        .checked_add(1)
        .ok_or_else(|| EncoderError::Backend("H264 SPS width overflow".into()))?;
    let height_mbs = bits
        .ue()?
        .checked_add(1)
        .ok_or_else(|| EncoderError::Backend("H264 SPS height overflow".into()))?;
    let frame_mbs_only = bits.bit()?;
    if frame_mbs_only == 0 {
        let _ = bits.bit()?;
    }
    let _direct_8x8 = bits.bit()?;
    let cropping = bits.bit()? != 0;
    let (left, right, top, bottom) = if cropping {
        (bits.ue()?, bits.ue()?, bits.ue()?, bits.ue()?)
    } else {
        (0, 0, 0, 0)
    };
    let crop_unit_y = if frame_mbs_only != 0 { 2 } else { 4 };
    let coded_width = u64::from(width_mbs) * 16;
    let coded_height = u64::from(height_mbs) * 16 * if frame_mbs_only != 0 { 1 } else { 2 };
    let crop_x = (u64::from(left) + u64::from(right)) * 2;
    let crop_y = (u64::from(top) + u64::from(bottom)) * crop_unit_y;
    let visible_width = coded_width
        .checked_sub(crop_x)
        .ok_or_else(|| EncoderError::Backend("invalid H264 SPS horizontal cropping".into()))?;
    let visible_height = coded_height
        .checked_sub(crop_y)
        .ok_or_else(|| EncoderError::Backend("invalid H264 SPS vertical cropping".into()))?;
    if visible_width != u64::from(expected_width) || visible_height != u64::from(expected_height) {
        return Err(EncoderError::Backend(format!(
            "H264 SPS dimensions {visible_width}x{visible_height} do not match {}x{}",
            expected_width, expected_height
        )));
    }
    Ok(())
}

fn skip_scaling_list(bits: &mut BitReader, size: usize) -> Result<(), EncoderError> {
    let mut next_scale = 8_i32;
    let mut last_scale = 8_i32;
    for _ in 0..size {
        if next_scale != 0 {
            next_scale = (last_scale + bits.se()? + 256) % 256;
        }
        if next_scale != 0 {
            last_scale = next_scale;
        }
    }
    Ok(())
}

fn validate_pps(payload: &[u8]) -> Result<(), EncoderError> {
    let mut bits = BitReader::new(payload);
    let pps_id = bits.ue()?;
    let sps_id = bits.ue()?;
    if pps_id > 255 || sps_id > 31 {
        return Err(EncoderError::Backend("invalid H264 PPS/SPS ID".into()));
    }
    let _entropy_coding_mode = bits.bit()?;
    let _bottom_field_pic_order = bits.bit()?;
    if bits.ue()? != 0 {
        return Err(EncoderError::Backend(
            "unexpected H264 slice groups in VA-API PPS".into(),
        ));
    }
    let _num_ref_idx_l0 = bits.ue()?;
    let _num_ref_idx_l1 = bits.ue()?;
    let _weighted_pred = bits.bit()?;
    let _weighted_bipred = bits.read(2)?;
    let _pic_init_qp = bits.se()?;
    let _pic_init_qs = bits.se()?;
    let _chroma_qp = bits.se()?;
    let _deblocking_filter_control = bits.bit()?;
    let _constrained_intra_pred = bits.bit()?;
    let _redundant_pic_cnt = bits.bit()?;
    if bits.remaining() == 0 {
        return Err(EncoderError::Backend("truncated H264 PPS".into()));
    }
    Ok(())
}

fn validate_slice(payload: &[u8], idr: bool) -> Result<(), EncoderError> {
    let mut bits = BitReader::new(payload);
    if bits.ue()? != 0 {
        return Err(EncoderError::Backend(
            "first H264 slice does not start at macroblock zero".into(),
        ));
    }
    let slice_type = bits.ue()?;
    let family = slice_type % 5;
    if slice_type > 9 || (idr && family != 2) || (!idr && family != 0 && family != 2) {
        return Err(EncoderError::Backend(format!(
            "unexpected H264 slice_type {slice_type} (IDR={idr})"
        )));
    }
    if bits.ue()? > 255 || bits.remaining() == 0 {
        return Err(EncoderError::Backend("invalid H264 slice PPS ID".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_frame(
        format: PixelFormat,
        width: u32,
        height: u32,
        stride: usize,
        data: Vec<u8>,
    ) -> VideoFrame {
        VideoFrame {
            width,
            height,
            format,
            stride,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 30,
            data,
        }
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn va_abi_layouts_match_linux_headers() {
        assert_eq!(std::mem::size_of::<VaConfigAttrib>(), 8);
        assert_eq!(std::mem::size_of::<VaSurfaceAttrib>(), 24);
        assert_eq!(std::mem::size_of::<VaImageFormat>(), 48);
        assert_eq!(std::mem::size_of::<VaImage>(), 120);
        assert_eq!(std::mem::size_of::<VaPictureH264>(), 36);

        assert_eq!(
            std::mem::size_of::<VaEncSequenceParameterBufferH264>(),
            1132
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSequenceParameterBufferH264, seq_fields),
            28
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSequenceParameterBufferH264, offset_for_ref_frame),
            44
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSequenceParameterBufferH264, frame_cropping_flag),
            1068
        );
        assert_eq!(
            std::mem::offset_of!(
                VaEncSequenceParameterBufferH264,
                vui_parameters_present_flag
            ),
            1088
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSequenceParameterBufferH264, time_scale),
            1112
        );

        assert_eq!(std::mem::size_of::<VaEncPictureParameterBufferH264>(), 648);
        assert_eq!(
            std::mem::offset_of!(VaEncPictureParameterBufferH264, coded_buf),
            612
        );
        assert_eq!(
            std::mem::offset_of!(VaEncPictureParameterBufferH264, frame_num),
            620
        );
        assert_eq!(
            std::mem::offset_of!(VaEncPictureParameterBufferH264, pic_fields),
            628
        );

        assert_eq!(std::mem::size_of::<VaEncSliceParameterBufferH264>(), 3140);
        assert_eq!(
            std::mem::offset_of!(VaEncSliceParameterBufferH264, ref_pic_list0),
            36
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSliceParameterBufferH264, luma_log2_weight_denom),
            2340
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSliceParameterBufferH264, luma_weight_l0),
            2344
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSliceParameterBufferH264, cabac_init_idc),
            3118
        );
        assert_eq!(
            std::mem::offset_of!(VaEncSliceParameterBufferH264, reserved),
            3124
        );

        assert_eq!(std::mem::size_of::<VaEncMiscParameterRateControl>(), 60);
        assert_eq!(std::mem::size_of::<MiscRateControl>(), 64);
        assert_eq!(std::mem::size_of::<VaEncMiscParameterFrameRate>(), 24);
        assert_eq!(std::mem::size_of::<MiscFrameRate>(), 28);
        assert_eq!(std::mem::size_of::<VaEncPackedHeaderParameterBuffer>(), 28);
        assert_eq!(
            std::mem::offset_of!(VaEncPackedHeaderParameterBuffer, has_emulation_bytes),
            8
        );
        assert_eq!(
            std::mem::offset_of!(VaEncPackedHeaderParameterBuffer, reserved),
            12
        );
        assert_eq!(std::mem::size_of::<VaCodedBufferSegment>(), 48);
        assert_eq!(std::mem::offset_of!(VaCodedBufferSegment, buf), 16);
        assert_eq!(std::mem::offset_of!(VaCodedBufferSegment, next), 24);
    }

    #[test]
    fn packed_header_writer_tracks_escaping_and_unaligned_bits() {
        let mut aligned = BitWriter::default();
        aligned.bits(0, 16);
        aligned.bits(1, 8);
        aligned.rbsp_trailing_bits();
        let aligned = aligned.into_nal(0x68);
        assert_eq!(aligned.data, [0, 0, 0, 1, 0x68, 0, 0, 3, 1, 0x80]);
        assert_eq!(aligned.bit_length as usize, aligned.data.len() * 8);
        assert_eq!(rbsp(&aligned.data[5..]), [0, 0, 1, 0x80]);

        let mut unaligned = BitWriter::default();
        unaligned.bits(0b101, 3);
        let unaligned = unaligned.into_nal(0x65);
        assert_eq!(unaligned.data, [0, 0, 0, 1, 0x65, 0xa0]);
        assert_eq!(unaligned.bit_length, 43);
    }

    #[test]
    #[ignore]
    fn profile_nv12_conversion() {
        let width = 2560;
        let height = 1440;
        let stride = width * 4;
        let data: Vec<u8> = (0..stride * height)
            .map(|index| (index as u32).wrapping_mul(37) as u8)
            .collect();
        let frame = test_frame(
            PixelFormat::Bgra8,
            width as u32,
            height as u32,
            stride,
            data,
        );
        let start = std::time::Instant::now();
        let mut checksum = 0_u64;
        for _ in 0..30 {
            let output = frame_to_nv12(&frame, width as u32, height as u32).unwrap();
            checksum ^= u64::from(output[output.len() / 2]);
        }
        let elapsed = start.elapsed();
        println!(
            "nv12: 30 frames 2560x1440 in {:?} ({:.2} Mpixel/s) checksum={checksum}",
            elapsed,
            30.0 * width as f64 * height as f64 / elapsed.as_secs_f64() / 1_000_000.0
        );
    }

    #[test]
    fn rgba_and_bgra_convert_to_identical_bt709_nv12() {
        let pixels = [
            [255, 0, 0, 255],
            [0, 255, 0, 128],
            [0, 0, 255, 0],
            [255, 255, 255, 255],
        ];
        let rgba = pixels.concat();
        let bgra: Vec<u8> = pixels
            .iter()
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
            .collect();
        let rgba = test_frame(PixelFormat::Rgba8, 2, 2, 8, rgba);
        let bgra = test_frame(PixelFormat::Bgra8, 2, 2, 8, bgra);
        let rgba_nv12 = frame_to_nv12(&rgba, 2, 2).unwrap();
        let bgra_nv12 = frame_to_nv12(&bgra, 2, 2).unwrap();
        assert_eq!(rgba_nv12, bgra_nv12);
        assert_eq!(rgba_nv12, vec![63, 172, 32, 235, 128, 128]);
    }

    #[test]
    fn rgba_padding_does_not_change_visible_samples() {
        let data: Vec<u8> = (0..32).collect();
        let compact = test_frame(PixelFormat::Rgba8, 2, 2, 8, data.clone());
        let mut padded_data = Vec::new();
        padded_data.extend_from_slice(&data[..8]);
        padded_data.extend_from_slice(&[0xaa; 4]);
        padded_data.extend_from_slice(&data[8..16]);
        padded_data.extend_from_slice(&[0xbb; 4]);
        let padded = test_frame(PixelFormat::Rgba8, 2, 2, 12, padded_data);
        assert_eq!(
            frame_to_nv12(&compact, 2, 2).unwrap(),
            frame_to_nv12(&padded, 2, 2).unwrap()
        );
    }

    #[test]
    fn nv12_simd_matches_portable_bit_for_bit() {
        for &(width, height) in &[
            (2_usize, 2_usize),
            (6, 4),
            (8, 4),
            (10, 2),
            (16, 4),
            (18, 6),
            (34, 4),
        ] {
            let stride = width * 4 + 12;
            let data: Vec<u8> = (0..stride * height)
                .map(|index| (index as u32).wrapping_mul(73).wrapping_add(19) as u8)
                .collect();
            for format in [PixelFormat::Rgba8, PixelFormat::Bgra8] {
                let frame = test_frame(format, width as u32, height as u32, stride, data.clone());
                let mut expected = vec![0_u8; width * height * 3 / 2];
                let mut actual = expected.clone();
                rgba_to_nv12_portable(&frame, &mut expected);
                rgba_to_nv12(&frame, &mut actual);
                assert_eq!(actual, expected, "{format:?} {width}x{height}");
            }
        }
    }

    #[test]
    fn nv12_padded_stride_is_packed_correctly() {
        let mut data = vec![0xee; 36];
        for row in 0..4 {
            for column in 0..4 {
                data[row * 6 + column] = (row * 4 + column) as u8;
            }
        }
        let chroma = [10, 20, 30, 40, 50, 60, 70, 80];
        for row in 0..2 {
            for column in 0..4 {
                data[24 + row * 6 + column] = chroma[row * 4 + column];
            }
        }
        let frame = test_frame(PixelFormat::Nv12, 4, 4, 6, data);
        let converted = frame_to_nv12(&frame, 4, 4).unwrap();
        assert_eq!(&converted[..16], (0..16).collect::<Vec<u8>>().as_slice());
        assert_eq!(&converted[16..], chroma.as_slice());
    }

    #[test]
    fn yuv420p_compact_chroma_stride_is_interleaved() {
        let mut data = vec![0xee; 36];
        for row in 0..4 {
            for column in 0..4 {
                data[row * 6 + column] = 20 + (row * 4 + column) as u8;
            }
        }
        for (offset, samples) in [(24, [90, 91]), (27, [92, 93])] {
            data[offset..offset + 2].copy_from_slice(&samples);
        }
        for (offset, samples) in [(30, [100, 101]), (33, [102, 103])] {
            data[offset..offset + 2].copy_from_slice(&samples);
        }
        let frame = test_frame(PixelFormat::Yuv420p, 4, 4, 6, data);
        let converted = frame_to_nv12(&frame, 4, 4).unwrap();
        assert_eq!(&converted[..16], (20..36).collect::<Vec<u8>>().as_slice());
        assert_eq!(
            &converted[16..],
            [90, 100, 91, 101, 92, 102, 93, 103].as_slice()
        );
    }

    #[test]
    fn yuv420p_equal_stride_layout_is_accepted() {
        let mut data = vec![0xee; 32];
        for (index, byte) in data[..16].iter_mut().enumerate() {
            *byte = index as u8;
        }
        data[16..18].copy_from_slice(&[70, 71]);
        data[20..22].copy_from_slice(&[72, 73]);
        data[24..26].copy_from_slice(&[80, 81]);
        data[28..30].copy_from_slice(&[82, 83]);
        let frame = test_frame(PixelFormat::Yuv420p, 4, 4, 4, data);
        let converted = frame_to_nv12(&frame, 4, 4).unwrap();
        assert_eq!(&converted[..16], (0..16).collect::<Vec<u8>>().as_slice());
        assert_eq!(
            &converted[16..],
            [70, 80, 71, 81, 72, 82, 73, 83].as_slice()
        );
    }

    #[test]
    fn conversion_rejects_truncated_and_odd_frames() {
        for (format, stride) in [
            (PixelFormat::Rgba8, 16),
            (PixelFormat::Nv12, 4),
            (PixelFormat::Yuv420p, 4),
        ] {
            let frame = test_frame(format, 4, 4, stride, vec![0; 23]);
            assert!(frame_to_nv12(&frame, 4, 4).is_err(), "{format:?}");
        }
        let odd = test_frame(PixelFormat::Rgba8, 3, 2, 12, vec![0; 24]);
        assert!(frame_to_nv12(&odd, 3, 2).is_err());
    }

    #[test]
    fn frame_rate_reduction_handles_fractional_and_extreme_values() {
        assert_eq!(
            reduced_frame_rate(FrameRate::new(60_000, 1_000)).unwrap(),
            FrameRate::fps(60)
        );
        assert_eq!(
            reduced_frame_rate(FrameRate::new(30_000, 1_001)).unwrap(),
            FrameRate::new(30_000, 1_001)
        );
        assert!(reduced_frame_rate(FrameRate::new(u32::MAX, 1)).is_ok());
        assert!(reduced_frame_rate(FrameRate::new(0, 1)).is_err());
    }

    #[derive(Default)]
    struct TestBitWriter {
        bytes: Vec<u8>,
        current: u8,
        used: u8,
    }

    impl TestBitWriter {
        fn bit(&mut self, value: bool) {
            self.current = (self.current << 1) | u8::from(value);
            self.used += 1;
            if self.used == 8 {
                self.bytes.push(self.current);
                self.current = 0;
                self.used = 0;
            }
        }

        fn bits(&mut self, value: u32, count: usize) {
            for shift in (0..count).rev() {
                self.bit(value & (1 << shift) != 0);
            }
        }

        fn ue(&mut self, value: u32) {
            let code = value.checked_add(1).unwrap();
            let width = (32 - code.leading_zeros()) as usize;
            for _ in 1..width {
                self.bit(false);
            }
            self.bits(code, width);
        }

        fn se(&mut self, value: i32) {
            self.ue(if value <= 0 {
                value.unsigned_abs() * 2
            } else {
                value as u32 * 2 - 1
            });
        }

        fn finish(mut self) -> Vec<u8> {
            self.bit(true);
            if self.used != 0 {
                self.current <<= 8 - self.used;
                self.bytes.push(self.current);
            }
            self.bytes
        }
    }

    fn escape_rbsp(payload: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        let mut zeros = 0_u8;
        for byte in payload {
            if zeros >= 2 && *byte <= 3 {
                output.push(3);
                zeros = 0;
            }
            output.push(*byte);
            if *byte == 0 {
                zeros = zeros.saturating_add(1);
            } else {
                zeros = 0;
            }
        }
        output
    }

    fn test_nal(header: u8, payload: &[u8]) -> Vec<u8> {
        let mut output = vec![0, 0, 0, 1, header];
        output.extend_from_slice(&escape_rbsp(payload));
        output
    }

    fn test_sps(profile: VideoProfile, width: u32, height: u32) -> Vec<u8> {
        let profile_idc = match profile {
            VideoProfile::H264Baseline => 66,
            VideoProfile::H264Main => 77,
            VideoProfile::H264High => 100,
            _ => unreachable!(),
        };
        let coded_width = (width + 15) & !15;
        let coded_height = (height + 15) & !15;
        let mut bits = TestBitWriter::default();
        bits.bits(profile_idc, 8);
        bits.bits(
            if profile == VideoProfile::H264Baseline {
                0x40
            } else {
                0
            },
            8,
        );
        bits.bits(41, 8);
        bits.ue(0);
        if profile == VideoProfile::H264High {
            bits.ue(1);
            bits.ue(0);
            bits.ue(0);
            bits.bit(false);
            bits.bit(false);
        }
        bits.ue(4);
        bits.ue(0);
        bits.ue(4);
        bits.ue(1);
        bits.bit(false);
        bits.ue(coded_width / 16 - 1);
        bits.ue(coded_height / 16 - 1);
        bits.bit(true);
        bits.bit(true);
        let cropping = coded_width != width || coded_height != height;
        bits.bit(cropping);
        if cropping {
            bits.ue(0);
            bits.ue((coded_width - width) / 2);
            bits.ue(0);
            bits.ue((coded_height - height) / 2);
        }
        bits.bit(false);
        bits.finish()
    }

    fn test_pps(profile: VideoProfile) -> Vec<u8> {
        let mut bits = TestBitWriter::default();
        bits.ue(0);
        bits.ue(0);
        bits.bit(profile != VideoProfile::H264Baseline);
        bits.bit(false);
        bits.ue(0);
        bits.ue(0);
        bits.ue(0);
        bits.bit(false);
        bits.bits(0, 2);
        bits.se(0);
        bits.se(0);
        bits.se(0);
        bits.bit(true);
        bits.bit(false);
        bits.bit(false);
        bits.finish()
    }

    fn test_slice(idr: bool) -> Vec<u8> {
        let mut bits = TestBitWriter::default();
        bits.ue(0);
        bits.ue(if idr { 2 } else { 0 });
        bits.ue(0);
        bits.finish()
    }

    fn test_keyframe(profile: VideoProfile, width: u32, height: u32) -> Vec<u8> {
        let mut output = test_nal(0x67, &test_sps(profile, width, height));
        output.extend_from_slice(&test_nal(0x68, &test_pps(profile)));
        output.extend_from_slice(&test_nal(0x65, &test_slice(true)));
        output
    }

    #[test]
    fn annexb_validation_accepts_real_syntax_for_all_h264_profiles() {
        for profile in [
            VideoProfile::H264High,
            VideoProfile::H264Main,
            VideoProfile::H264Baseline,
        ] {
            let summary =
                validate_annexb(&test_keyframe(profile, 64, 64), true, profile, 64, 64).unwrap();
            assert!(summary.has_idr);
            assert_eq!(summary.types, [7, 8, 5]);
            let non_idr = test_nal(0x41, &test_slice(false));
            let summary = validate_annexb(&non_idr, false, profile, 64, 64).unwrap();
            assert!(!summary.has_idr);
            assert_eq!(summary.types, [1]);
        }
    }

    #[test]
    fn annexb_validation_checks_cropping_and_emulation_prevention() {
        let stream = test_keyframe(VideoProfile::H264High, 34, 18);
        validate_annexb(&stream, true, VideoProfile::H264High, 34, 18).unwrap();
        assert_eq!(rbsp(&[0, 0, 3, 1, 0, 0, 3, 0, 4]), [0, 0, 1, 0, 0, 0, 4]);
    }

    #[test]
    fn annexb_validation_rejects_missing_or_mismatched_nals() {
        assert!(validate_annexb(&[0x67, 0], true, VideoProfile::H264High, 64, 64).is_err());
        let idr_only = test_nal(0x65, &test_slice(true));
        assert!(validate_annexb(&idr_only, true, VideoProfile::H264High, 64, 64).is_err());
        let bad_idr = test_nal(0x05, &test_slice(true));
        assert!(validate_annexb(&bad_idr, true, VideoProfile::H264High, 64, 64).is_err());
        assert!(validate_annexb(
            &test_keyframe(VideoProfile::H264High, 64, 64),
            true,
            VideoProfile::H264High,
            32,
            64
        )
        .is_err());
        let no_slice = test_nal(0x67, &test_sps(VideoProfile::H264High, 64, 64));
        assert!(validate_annexb(&no_slice, false, VideoProfile::H264High, 64, 64).is_err());
    }

    fn smoke_settings(frame_rate: FrameRate, profile: VideoProfile) -> EncoderSettings {
        let mut video = VideoParameters::new(VideoCodec::H264, 320, 180, frame_rate);
        video.profile = profile;
        video.level = 41;
        video.bitrate_kbps = 2_000;
        let mut settings = EncoderSettings::new(Some(video), None);
        settings.rate_control = RateControl::Cbr {
            bitrate_kbps: 2_000,
        };
        settings.keyframe_interval = 3;
        settings.max_b_frames = 0;
        settings
    }

    #[test]
    #[ignore = "requires AMD VA-API hardware at renderD128 and renderD129"]
    fn real_amd_h264_smoke() {
        let mut failures = Vec::new();
        for device in ["/dev/dri/renderD128", "/dev/dri/renderD129"] {
            let backend = VaapiBackend::with_device(device);
            match backend.probe() {
                Ok(capabilities) => eprintln!("VA-API capabilities: {capabilities:#?}"),
                Err(error) => {
                    failures.push(format!("{device} probe: {error}"));
                    continue;
                }
            }
            for profile in [
                VideoProfile::H264High,
                VideoProfile::H264Main,
                VideoProfile::H264Baseline,
            ] {
                for rate in [
                    FrameRate::fps(30),
                    FrameRate::fps(60),
                    FrameRate::new(30_000, 1_001),
                ] {
                    match backend.smoke_test(&smoke_settings(rate, profile), 8) {
                        Ok(report) => {
                            eprintln!("VA-API real encode: {report:#?}");
                            if report.frames != 8
                                || report.packets != 8
                                || report.keyframes != 3
                                || report.encoded_bytes == 0
                                || report.profile != profile
                                || ![7, 8, 5, 1]
                                    .into_iter()
                                    .all(|nal| report.nal_unit_types.contains(&nal))
                            {
                                failures.push(format!(
                                    "{device} {profile:?} at {rate:?}: bad report {report:?}"
                                ));
                            }
                        }
                        Err(error) => {
                            failures.push(format!("{device} {profile:?} at {rate:?}: {error}"))
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
