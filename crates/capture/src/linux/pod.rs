//! Minimal SPA POD serialization/parsing for PipeWire raw video formats.
//!
//! Only the fixed-size properties needed to negotiate a raw video stream are
//! implemented. The layout mirrors `spa/pod/pod.h` and `spa/param/format.h`.

use liucast_codec::PixelFormat;

pub(crate) const SPA_TYPE_ID: u32 = 3;
pub(crate) const SPA_TYPE_RECTANGLE: u32 = 10;
pub(crate) const SPA_TYPE_FRACTION: u32 = 11;
pub(crate) const SPA_TYPE_OBJECT: u32 = 15;

pub(crate) const SPA_TYPE_OBJECT_FORMAT: u32 = 0x4_0003;
pub(crate) const SPA_PARAM_ENUM_FORMAT: u32 = 3;
pub(crate) const SPA_PARAM_FORMAT: u32 = 4;

pub(crate) const SPA_FORMAT_MEDIA_TYPE: u32 = 1;
pub(crate) const SPA_FORMAT_MEDIA_SUBTYPE: u32 = 2;
pub(crate) const SPA_FORMAT_VIDEO_FORMAT: u32 = 0x2_0001;
pub(crate) const SPA_FORMAT_VIDEO_SIZE: u32 = 0x2_0003;
pub(crate) const SPA_FORMAT_VIDEO_FRAMERATE: u32 = 0x2_0004;

pub(crate) const SPA_MEDIA_TYPE_VIDEO: u32 = 2;
pub(crate) const SPA_MEDIA_SUBTYPE_RAW: u32 = 1;

pub(crate) const SPA_VIDEO_FORMAT_RGBX: u32 = 7;
pub(crate) const SPA_VIDEO_FORMAT_BGRX: u32 = 8;
pub(crate) const SPA_VIDEO_FORMAT_RGBA: u32 = 11;
pub(crate) const SPA_VIDEO_FORMAT_BGRA: u32 = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ParsedVideoFormat {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub fps_num: u32,
    pub fps_den: u32,
}

pub(crate) fn format_to_pixel_format(format: u32) -> Option<PixelFormat> {
    match format {
        SPA_VIDEO_FORMAT_BGRX => Some(PixelFormat::Bgrx8),
        SPA_VIDEO_FORMAT_BGRA => Some(PixelFormat::Bgra8),
        SPA_VIDEO_FORMAT_RGBX => Some(PixelFormat::Rgbx8),
        SPA_VIDEO_FORMAT_RGBA => Some(PixelFormat::Rgba8),
        _ => None,
    }
}

/// Builds `SPA_TYPE_OBJECT_Format` with `SPA_PARAM_EnumFormat` id for raw BGRx
/// video. Returns a POD buffer whose bytes must stay alive during
/// `pw_stream_connect`.
pub(crate) fn raw_video_format_pod(width: u32, height: u32, fps: u32, format: u32) -> Vec<u8> {
    let mut output = Vec::with_capacity(128);
    output.extend_from_slice(&0_u32.to_le_bytes());
    output.extend_from_slice(&SPA_TYPE_OBJECT.to_le_bytes());
    output.extend_from_slice(&SPA_TYPE_OBJECT_FORMAT.to_le_bytes());
    output.extend_from_slice(&SPA_PARAM_ENUM_FORMAT.to_le_bytes());

    push_id_property(&mut output, SPA_FORMAT_MEDIA_TYPE, SPA_MEDIA_TYPE_VIDEO);
    push_id_property(&mut output, SPA_FORMAT_MEDIA_SUBTYPE, SPA_MEDIA_SUBTYPE_RAW);
    push_id_property(&mut output, SPA_FORMAT_VIDEO_FORMAT, format);
    // Size and framerate are intentionally left to the source fixate: the
    // portal/KMS source may be variable-rate, and `param_changed` reports the
    // negotiated dimensions/fps. Requested values stay available for tests.
    let _ = (width, height, fps);

    let body_size = (output.len() - 8) as u32;
    output[0..4].copy_from_slice(&body_size.to_le_bytes());
    output
}

fn push_property_header(output: &mut Vec<u8>, key: u32) {
    output.extend_from_slice(&key.to_le_bytes());
    output.extend_from_slice(&0_u32.to_le_bytes());
}

fn push_id_property(output: &mut Vec<u8>, key: u32, value: u32) {
    push_property_header(output, key);
    output.extend_from_slice(&4_u32.to_le_bytes());
    output.extend_from_slice(&SPA_TYPE_ID.to_le_bytes());
    output.extend_from_slice(&value.to_le_bytes());
    output.extend_from_slice(&0_u32.to_le_bytes());
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .and_then(|value| value.try_into().ok())
        .map(u32::from_le_bytes)
}

/// Parses the subset of `SPA_TYPE_OBJECT_Format` emitted by PipeWire
/// `param_changed` events. Unknown properties are skipped safely.
pub(crate) fn parse_video_format_pod(bytes: &[u8]) -> Option<ParsedVideoFormat> {
    if bytes.len() < 16
        || u32_at(bytes, 4)? != SPA_TYPE_OBJECT
        || u32_at(bytes, 8)? != SPA_TYPE_OBJECT_FORMAT
    {
        return None;
    }
    let body_size = u32_at(bytes, 0)? as usize;
    if body_size + 8 > bytes.len() {
        return None;
    }
    let end = body_size + 8;
    let mut offset = 16_usize;
    let mut parsed = ParsedVideoFormat {
        width: 0,
        height: 0,
        format: 0,
        fps_num: 0,
        fps_den: 0,
    };
    while offset + 8 <= end {
        let key = u32_at(bytes, offset)?;
        let value_offset = offset + 8;
        let value_size = u32_at(bytes, value_offset)? as usize;
        let value_type = u32_at(bytes, value_offset + 4)?;
        if value_size > end.saturating_sub(value_offset + 8) {
            return None;
        }
        let body = value_offset + 8;
        match (key, value_type) {
            (SPA_FORMAT_MEDIA_TYPE, SPA_TYPE_ID) => {
                if u32_at(bytes, body)? != SPA_MEDIA_TYPE_VIDEO {
                    return None;
                }
            }
            (SPA_FORMAT_MEDIA_SUBTYPE, SPA_TYPE_ID) => {
                if u32_at(bytes, body)? != SPA_MEDIA_SUBTYPE_RAW {
                    return None;
                }
            }
            (SPA_FORMAT_VIDEO_FORMAT, SPA_TYPE_ID) => {
                parsed.format = u32_at(bytes, body)?;
            }
            (SPA_FORMAT_VIDEO_SIZE, SPA_TYPE_RECTANGLE) => {
                parsed.width = u32_at(bytes, body)?;
                parsed.height = u32_at(bytes, body + 4)?;
            }
            (SPA_FORMAT_VIDEO_FRAMERATE, SPA_TYPE_FRACTION) => {
                parsed.fps_num = u32_at(bytes, body)?;
                parsed.fps_den = u32_at(bytes, body + 4)?;
            }
            _ => {}
        }
        let consumed = 8 + 8 + value_size;
        offset = offset.checked_add(consumed)?;
        if !offset.is_multiple_of(8) {
            offset = offset.checked_add(8 - offset % 8)?;
        }
    }
    if parsed.format == 0 {
        return None;
    }
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_video_format_round_trips() {
        let pod = raw_video_format_pod(2560, 1440, 30, SPA_VIDEO_FORMAT_BGRX);
        assert_eq!(pod.len() % 8, 0);
        assert_eq!(u32_at(&pod, 0), Some((pod.len() - 8) as u32));
        let parsed = parse_video_format_pod(&pod).unwrap();
        assert_eq!(parsed.format, SPA_VIDEO_FORMAT_BGRX);
        assert_eq!(
            format_to_pixel_format(parsed.format),
            Some(PixelFormat::Bgrx8)
        );
        assert_eq!(
            format_to_pixel_format(SPA_VIDEO_FORMAT_BGRA),
            Some(PixelFormat::Bgra8)
        );
        assert_eq!(
            format_to_pixel_format(SPA_VIDEO_FORMAT_RGBX),
            Some(PixelFormat::Rgbx8)
        );
        assert_eq!(
            format_to_pixel_format(SPA_VIDEO_FORMAT_RGBA),
            Some(PixelFormat::Rgba8)
        );
    }

    #[test]
    fn parser_rejects_truncated_or_wrong_objects() {
        let pod = raw_video_format_pod(640, 360, 60, SPA_VIDEO_FORMAT_BGRX);
        assert!(parse_video_format_pod(&pod[..20]).is_none());
        let mut wrong = pod.clone();
        wrong[4..8].copy_from_slice(&SPA_TYPE_ID.to_le_bytes());
        assert!(parse_video_format_pod(&wrong).is_none());
    }
}
