use super::{
    Availability, EncoderBackend, EncoderBackendInfo, EncoderBackendKind, NativeProbeBackend,
};

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CString};

    #[cfg_attr(not(target_env = "musl"), link(name = "dl"))]
    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    fn library_has_symbol(library: &str, symbol: &str) -> bool {
        let Ok(library) = CString::new(library) else {
            return false;
        };
        let Ok(symbol) = CString::new(symbol) else {
            return false;
        };
        // SAFETY: both strings are NUL-terminated and the handle is closed on
        // every path after a successful dlopen.
        unsafe {
            let handle = dlopen(library.as_ptr(), 1);
            if handle.is_null() {
                return false;
            }
            let found = !dlsym(handle, symbol.as_ptr()).is_null();
            let _ = dlclose(handle);
            found
        }
    }

    fn device_exists(directory: &str, prefix: &str) -> bool {
        std::fs::read_dir(directory)
            .ok()
            .into_iter()
            .flat_map(|entries| entries.filter_map(Result::ok))
            .any(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
    }

    fn backend(
        kind: EncoderBackendKind,
        name: &str,
        hardware: bool,
        codecs: Vec<liucast_codec::Codec>,
        detected: bool,
        detected_reason: &str,
        missing_reason: &str,
    ) -> Box<dyn EncoderBackend> {
        let (availability, reason) = if detected {
            (Availability::Detected, detected_reason)
        } else {
            (Availability::Unavailable, missing_reason)
        };
        Box::new(NativeProbeBackend {
            info: EncoderBackendInfo {
                kind,
                name: name.into(),
                hardware,
                supported_codecs: codecs,
                availability,
                reason: reason.into(),
            },
        })
    }

    pub(crate) fn backends() -> Vec<Box<dyn EncoderBackend>> {
        use liucast_codec::{Codec, VideoCodec};

        use crate::vaapi::VaapiBackend;

        let dri = device_exists("/dev/dri", "renderD") || device_exists("/dev/dri", "card");
        let video_devices = device_exists("/dev", "video");
        let vulkan = dri && library_has_symbol("libvulkan.so.1", "vkCreateInstance");
        let nvenc = library_has_symbol("libnvidia-encode.so.1", "NvEncodeAPICreateInstance");
        let amf = library_has_symbol("libamfrt64.so", "AMFInit");
        let qsv = library_has_symbol("libmfx.so.1", "MFXInit");

        vec![
            Box::new(VaapiBackend::new()),
            backend(
                EncoderBackendKind::VulkanVideo,
                "Vulkan Video native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                    Codec::Video(VideoCodec::Av1),
                ],
                vulkan,
                "Vulkan loader and DRM render node were found; video session is not implemented",
                "Vulkan loader or DRM render node not available",
            ),
            backend(
                EncoderBackendKind::V4l2M2m,
                "V4L2 memory-to-memory native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                ],
                video_devices,
                "V4L2 video devices were found; M2M capability/session is not implemented",
                "no /dev/video* device found",
            ),
            backend(
                EncoderBackendKind::Nvenc,
                "NVIDIA NVENC native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                ],
                nvenc,
                "NVENC entry point was found; encode session is not implemented",
                "NVENC runtime not found",
            ),
            backend(
                EncoderBackendKind::Amf,
                "AMD AMF native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                ],
                amf,
                "AMF entry point was found; encode session is not implemented",
                "AMF runtime not found",
            ),
            backend(
                EncoderBackendKind::Qsv,
                "Intel Quick Sync native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                ],
                qsv,
                "Media SDK entry point was found; encode session is not implemented",
                "Intel Media SDK runtime not found",
            ),
        ]
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    fn library_has_symbol(library: &str, symbol: &str) -> bool {
        let wide: Vec<u16> = std::ffi::OsStr::new(library)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut symbol = symbol.as_bytes().to_vec();
        symbol.push(0);
        // SAFETY: the library name is NUL-terminated UTF-16 and the symbol is
        // NUL-terminated ASCII. The module is freed before returning.
        unsafe {
            let module = LoadLibraryW(wide.as_ptr());
            if module.is_null() {
                return false;
            }
            let found = !GetProcAddress(module, symbol.as_ptr()).is_null();
            let _ = FreeLibrary(module);
            found
        }
    }

    fn backend(
        kind: EncoderBackendKind,
        name: &str,
        hardware: bool,
        codecs: Vec<liucast_codec::Codec>,
        detected: bool,
        detected_reason: &str,
        missing_reason: &str,
    ) -> Box<dyn EncoderBackend> {
        let (availability, reason) = if detected {
            (Availability::Detected, detected_reason)
        } else {
            (Availability::Unavailable, missing_reason)
        };
        Box::new(NativeProbeBackend {
            info: EncoderBackendInfo {
                kind,
                name: name.into(),
                hardware,
                supported_codecs: codecs,
                availability,
                reason: reason.into(),
            },
        })
    }

    pub(crate) fn backends() -> Vec<Box<dyn EncoderBackend>> {
        use liucast_codec::{AudioCodec, Codec, VideoCodec};

        let mf = library_has_symbol("mfplat.dll", "MFStartup");
        let dxgi = library_has_symbol("dxgi.dll", "CreateDXGIFactory1");
        let nvenc = library_has_symbol("nvEncodeAPI64.dll", "NvEncodeAPICreateInstance");
        let amf = library_has_symbol("amfrt64.dll", "AMFInit");
        let qsv = library_has_symbol("libmfx-gen.dll", "MFXInit")
            || library_has_symbol("libmfxhw64.dll", "MFXInit")
            || library_has_symbol("libmfx.dll", "MFXInit");
        vec![
            backend(
                EncoderBackendKind::MediaFoundation,
                "Windows Media Foundation native probe",
                false,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                    Codec::Video(VideoCodec::Av1),
                    Codec::Audio(AudioCodec::AacLc),
                ],
                mf,
                "Media Foundation runtime was found; encode session is not implemented",
                "Media Foundation runtime not found",
            ),
            backend(
                EncoderBackendKind::Dxgi,
                "DXGI surface/capture native probe",
                false,
                vec![Codec::Video(VideoCodec::RawRgba)],
                dxgi,
                "DXGI runtime was found; duplication/surface session is not implemented",
                "DXGI runtime not found",
            ),
            backend(
                EncoderBackendKind::Nvenc,
                "NVIDIA NVENC native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                ],
                nvenc,
                "NVENC entry point was found; encode session is not implemented",
                "NVENC runtime not found",
            ),
            backend(
                EncoderBackendKind::Amf,
                "AMD AMF native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                ],
                amf,
                "AMF entry point was found; encode session is not implemented",
                "AMF runtime not found",
            ),
            backend(
                EncoderBackendKind::Qsv,
                "Intel Quick Sync native probe",
                true,
                vec![
                    Codec::Video(VideoCodec::H264),
                    Codec::Video(VideoCodec::H265),
                ],
                qsv,
                "Quick Sync entry point was found; encode session is not implemented",
                "Quick Sync runtime not found",
            ),
        ]
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use super::*;

    pub(crate) fn backends() -> Vec<Box<dyn EncoderBackend>> {
        vec![Box::new(NativeProbeBackend {
            info: EncoderBackendInfo {
                kind: EncoderBackendKind::VideoToolbox,
                name: "VideoToolbox".into(),
                hardware: true,
                supported_codecs: vec![
                    liucast_codec::Codec::Video(liucast_codec::VideoCodec::H264),
                    liucast_codec::Codec::Video(liucast_codec::VideoCodec::H265),
                ],
                availability: Availability::Pending,
                reason: "Pending: macOS VideoToolbox backend is not implemented".into(),
            },
        })]
    }
}

pub(crate) use platform::backends;
