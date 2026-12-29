use alloc::vec;
use alloc::vec::Vec;

use crate::bitstream::{annexb_from_nal, escape_rbsp, obu, split_annex_b, BitWriter};
use crate::color::VideoColorInfo;
use crate::{
    ChromaSubsampling, Codec, CodecConfig, CodecError, VideoCodec, VideoParameters, VideoProfile,
};

pub fn video_config(parameters: VideoParameters) -> Result<CodecConfig, CodecError> {
    video_config_with_color(parameters, VideoColorInfo::default())
}

/// Builds the complete `CodecConfig` (codec private + bitstream header) for
/// `parameters`, tagging the parameter sets with `color` (VUI / AV1
/// `color_config`). The default [`VideoColorInfo::BT709_LIMITED`] reproduces the
/// historical bytes exactly.
pub fn video_config_with_color(
    parameters: VideoParameters,
    color: VideoColorInfo,
) -> Result<CodecConfig, CodecError> {
    // TODO(opt-hw): parameter-set generation is bit-oriented and mostly cold.
    // Keep it scalar unless profiling shows header churn; prefer byte-aligned
    // SIMD Exp-Golomb writers only if the target supports them with a fallback.
    match parameters.codec {
        VideoCodec::H264 => h264_config_with_color(parameters, color),
        VideoCodec::H265 => h265_config_with_color(parameters, color),
        VideoCodec::Av1 => av1_config_with_color(parameters, color),
        VideoCodec::Vp9 => vp9_config(parameters),
        VideoCodec::RawRgba => Ok(CodecConfig {
            codec: Codec::Video(VideoCodec::RawRgba),
            video: Some(parameters),
            audio: None,
            codec_private: Vec::new(),
            bitstream_header: Vec::new(),
        }),
    }
}

fn validate_video(parameters: &VideoParameters) -> Result<(), CodecError> {
    if parameters.width == 0 || parameters.height == 0 {
        return Err(CodecError::Invalid("video dimensions must be non-zero"));
    }
    if parameters.frame_rate.numerator == 0 || parameters.frame_rate.denominator == 0 {
        return Err(CodecError::Invalid("frame rate must be non-zero"));
    }
    if parameters.profile.codec() != parameters.codec {
        return Err(CodecError::Invalid("profile does not belong to codec"));
    }
    if parameters.bit_depth == 0 || parameters.bit_depth > 12 {
        return Err(CodecError::Invalid("unsupported bit depth"));
    }
    Ok(())
}

pub fn h264_config(parameters: VideoParameters) -> Result<CodecConfig, CodecError> {
    h264_config_with_color(parameters, VideoColorInfo::default())
}

pub fn h264_config_with_color(
    parameters: VideoParameters,
    color: VideoColorInfo,
) -> Result<CodecConfig, CodecError> {
    validate_video(&parameters)?;
    if parameters.chroma == ChromaSubsampling::Yuv420
        && (!parameters.width.is_multiple_of(2) || !parameters.height.is_multiple_of(2))
    {
        return Err(CodecError::Invalid("4:2:0 H.264 requires even dimensions"));
    }
    let (profile_idc, compatibility) = match parameters.profile {
        VideoProfile::H264Baseline => (66, 0xc0),
        VideoProfile::H264Main => (77, 0x40),
        VideoProfile::H264High => (100, 0x00),
        _ => return Err(CodecError::Invalid("profile is not H.264")),
    };
    if parameters.level > 255 {
        return Err(CodecError::Invalid("H.264 level does not fit in a byte"));
    }
    let sps_rbsp = h264_sps(&parameters, profile_idc, compatibility, color)?;
    let pps_rbsp = h264_pps(parameters.profile);
    let sps_nal = h264_nal(0x67, &sps_rbsp);
    let pps_nal = h264_nal(0x68, &pps_rbsp);
    let mut bitstream_header = annexb_from_nal(&sps_nal);
    bitstream_header.extend_from_slice(&annexb_from_nal(&pps_nal));
    let codec_private = h264_avcc_from_parameter_sets(&sps_nal, &pps_nal)?;

    Ok(CodecConfig {
        codec: Codec::Video(VideoCodec::H264),
        video: Some(parameters),
        audio: None,
        codec_private,
        bitstream_header,
    })
}

fn h264_nal(header: u8, rbsp: &[u8]) -> Vec<u8> {
    let escaped = escape_rbsp(rbsp);
    let mut nal = Vec::with_capacity(1 + escaped.len());
    nal.push(header);
    nal.extend_from_slice(&escaped);
    nal
}

/// Builds an ISO/IEC 14496-15 `AVCDecoderConfigurationRecord` (avcC) from
/// complete SPS and PPS NAL units, including their NAL header bytes and any
/// emulation-prevention bytes exactly as they appear in the elementary stream.
pub fn h264_avcc_from_parameter_sets(
    sps_nal: &[u8],
    pps_nal: &[u8],
) -> Result<Vec<u8>, CodecError> {
    if sps_nal.len() < 4 || sps_nal[0] & 0x1f != 7 {
        return Err(CodecError::Invalid("H.264 SPS NAL is missing or too short"));
    }
    if pps_nal.len() < 2 || pps_nal[0] & 0x1f != 8 {
        return Err(CodecError::Invalid("H.264 PPS NAL is missing or too short"));
    }
    let sps_len = u16::try_from(sps_nal.len())
        .map_err(|_| CodecError::Invalid("H.264 SPS exceeds 16-bit length"))?;
    let pps_len = u16::try_from(pps_nal.len())
        .map_err(|_| CodecError::Invalid("H.264 PPS exceeds 16-bit length"))?;
    let mut codec_private = Vec::with_capacity(11 + sps_nal.len() + pps_nal.len());
    codec_private.extend_from_slice(&[1, sps_nal[1], sps_nal[2], sps_nal[3], 0xff, 0xe1]);
    codec_private.extend_from_slice(&sps_len.to_be_bytes());
    codec_private.extend_from_slice(sps_nal);
    codec_private.push(1);
    codec_private.extend_from_slice(&pps_len.to_be_bytes());
    codec_private.extend_from_slice(pps_nal);
    Ok(codec_private)
}

/// First SPS (NAL type 7) and PPS (NAL type 8) extracted from an access unit.
pub type H264ParameterSets = (Vec<u8>, Vec<u8>);

/// Extracts the first SPS (NAL type 7) and PPS (NAL type 8) from an Annex-B
/// access unit. Returns `None` when either parameter set is absent.
pub fn h264_annexb_parameter_sets(annexb: &[u8]) -> Result<Option<H264ParameterSets>, CodecError> {
    let nals = split_annex_b(annexb)?;
    let mut sps = None;
    let mut pps = None;
    for nal in nals {
        let Some(header) = nal.first() else {
            continue;
        };
        match header & 0x1f {
            7 if sps.is_none() && nal.len() >= 4 => sps = Some(nal.to_vec()),
            8 if pps.is_none() && nal.len() >= 2 => pps = Some(nal.to_vec()),
            _ => {}
        }
    }
    Ok(match (sps, pps) {
        (Some(sps), Some(pps)) => Some((sps, pps)),
        _ => None,
    })
}

/// Builds an H.264 `CodecConfig` whose avcC matches the real parameter sets
/// emitted by an encoder. Falls back to the synthetic configuration when the
/// keyframe carries no SPS/PPS.
pub fn h264_config_from_keyframe(
    parameters: VideoParameters,
    keyframe_annexb: &[u8],
) -> Result<CodecConfig, CodecError> {
    let mut config = h264_config(parameters)?;
    if let Some((sps, pps)) = h264_annexb_parameter_sets(keyframe_annexb)? {
        config.codec_private = h264_avcc_from_parameter_sets(&sps, &pps)?;
        let mut header = annexb_from_nal(&sps);
        header.extend_from_slice(&annexb_from_nal(&pps));
        config.bitstream_header = header;
    }
    Ok(config)
}

/// First VPS (NAL type 32), SPS (NAL type 33) and PPS (NAL type 34) extracted
/// from an Annex-B access unit as complete NAL units.
pub type HevcParameterSets = (Vec<u8>, Vec<u8>, Vec<u8>);

/// Extracts the first VPS/SPS/PPS from an Annex-B access unit. Returns `None`
/// when any of the three parameter sets is absent.
pub fn hevc_annexb_parameter_sets(annexb: &[u8]) -> Result<Option<HevcParameterSets>, CodecError> {
    let nals = split_annex_b(annexb)?;
    let mut vps = None;
    let mut sps = None;
    let mut pps = None;
    for nal in nals {
        if nal.len() < 2 {
            continue;
        }
        match (nal[0] >> 1) & 0x3f {
            32 if vps.is_none() => vps = Some(nal.to_vec()),
            33 if sps.is_none() => sps = Some(nal.to_vec()),
            34 if pps.is_none() => pps = Some(nal.to_vec()),
            _ => {}
        }
    }
    Ok(match (vps, sps, pps) {
        (Some(vps), Some(sps), Some(pps)) => Some((vps, sps, pps)),
        _ => None,
    })
}

fn hvcc_header(profile_idc: u8, level: u8, bit_depth: u8, chroma: ChromaSubsampling) -> Vec<u8> {
    vec![
        1,
        profile_idc,
        (1_u8 << (7 - profile_idc.min(7))),
        0,
        0,
        0,
        0x90,
        0,
        0,
        0,
        0,
        0,
        level,
        0xf0,
        0x00,
        0xfc,
        0xfc | match chroma {
            ChromaSubsampling::Monochrome => 0,
            ChromaSubsampling::Yuv420 => 1,
            ChromaSubsampling::Yuv422 => 2,
            ChromaSubsampling::Yuv444 => 3,
        },
        0xf8 | bit_depth.saturating_sub(8),
        0xf8 | bit_depth.saturating_sub(8),
        0,
        0,
        0x07,
        3,
    ]
}

fn append_hvcc_array(codec_private: &mut Vec<u8>, nal: &[u8]) -> Result<(), CodecError> {
    let nal_type = (nal[0] >> 1) & 0x3f;
    let length = u16::try_from(nal.len())
        .map_err(|_| CodecError::Invalid("H.265 parameter set exceeds 16-bit length"))?;
    codec_private.push(0x80 | nal_type);
    codec_private.extend_from_slice(&1_u16.to_be_bytes());
    codec_private.extend_from_slice(&length.to_be_bytes());
    codec_private.extend_from_slice(nal);
    Ok(())
}

/// Builds an ISO/IEC 14496-15 `HEVCDecoderConfigurationRecord` (hvcC) from
/// complete VPS/SPS/PPS NAL units, including their 2-byte NAL headers and any
/// emulation-prevention bytes exactly as they appear in the elementary stream.
pub fn hevc_hvcc_from_parameter_sets(
    vps_nal: &[u8],
    sps_nal: &[u8],
    pps_nal: &[u8],
    profile_idc: u8,
    level: u8,
    bit_depth: u8,
    chroma: ChromaSubsampling,
) -> Result<Vec<u8>, CodecError> {
    if vps_nal.len() < 2 || (vps_nal[0] >> 1) & 0x3f != 32 {
        return Err(CodecError::Invalid("H.265 VPS NAL is missing or too short"));
    }
    if sps_nal.len() < 2 || (sps_nal[0] >> 1) & 0x3f != 33 {
        return Err(CodecError::Invalid("H.265 SPS NAL is missing or too short"));
    }
    if pps_nal.len() < 2 || (pps_nal[0] >> 1) & 0x3f != 34 {
        return Err(CodecError::Invalid("H.265 PPS NAL is missing or too short"));
    }
    let mut codec_private = hvcc_header(profile_idc, level, bit_depth, chroma);
    for nal in [vps_nal, sps_nal, pps_nal] {
        append_hvcc_array(&mut codec_private, nal)?;
    }
    Ok(codec_private)
}

fn h264_sps(
    parameters: &VideoParameters,
    profile_idc: u8,
    compatibility: u8,
    color: VideoColorInfo,
) -> Result<Vec<u8>, CodecError> {
    let mut writer = BitWriter::new();
    writer.write_bits(profile_idc as u64, 8);
    writer.write_bits(compatibility as u64, 8);
    writer.write_bits(parameters.level as u64, 8);
    writer.write_ue(0);
    if matches!(
        parameters.profile,
        VideoProfile::H264High | VideoProfile::H265Main10
    ) {
        // This branch is unreachable for H265 but keeps the H264 High fields
        // explicit and prevents accidental profile mixing.
    }
    if matches!(
        parameters.profile,
        VideoProfile::H264High | VideoProfile::H265Main10
    ) {
        // This branch is unreachable for H265 but keeps the H264 High fields
        // explicit and prevents accidental profile mixing.
    }
    if parameters.profile != VideoProfile::H264Baseline
        && parameters.profile != VideoProfile::H264Main
        && parameters.profile != VideoProfile::H264High
    {
        return Err(CodecError::Invalid("unsupported H.264 profile"));
    }
    if parameters.profile == VideoProfile::H264High {
        writer.write_ue(match parameters.chroma {
            ChromaSubsampling::Monochrome => 0,
            ChromaSubsampling::Yuv420 => 1,
            ChromaSubsampling::Yuv422 => 2,
            ChromaSubsampling::Yuv444 => 3,
        });
        writer.write_ue(parameters.bit_depth.saturating_sub(8) as u32);
        writer.write_ue(parameters.bit_depth.saturating_sub(8) as u32);
        writer.write_bit(false);
        writer.write_bit(false);
    }
    writer.write_ue(0); // log2_max_frame_num_minus4
    writer.write_ue(0); // pic_order_cnt_type
    writer.write_ue(0); // log2_max_pic_order_cnt_lsb_minus4
    writer.write_ue(1); // max_num_ref_frames
    writer.write_bit(false); // gaps_in_frame_num_value_allowed_flag

    let width_mbs = parameters.width.div_ceil(16);
    let height_map_units = parameters.height.div_ceil(16);
    writer.write_ue(width_mbs - 1);
    writer.write_ue(height_map_units - 1);
    writer.write_bit(true); // frame_mbs_only_flag
    writer.write_bit(true); // direct_8x8_inference_flag

    let crop_unit_x = match parameters.chroma {
        ChromaSubsampling::Monochrome => 1,
        ChromaSubsampling::Yuv420 => 1,
        ChromaSubsampling::Yuv422 => 2,
        ChromaSubsampling::Yuv444 => 1,
    };
    let crop_unit_y = match parameters.chroma {
        ChromaSubsampling::Monochrome => 1,
        ChromaSubsampling::Yuv420 => 2,
        ChromaSubsampling::Yuv422 => 1,
        ChromaSubsampling::Yuv444 => 1,
    };
    let cropped_width = width_mbs * 16;
    let cropped_height = height_map_units * 16;
    let crop_right = (cropped_width - parameters.width) / crop_unit_x;
    let crop_bottom = (cropped_height - parameters.height) / crop_unit_y;
    let cropping = crop_right != 0 || crop_bottom != 0;
    writer.write_bit(cropping);
    if cropping {
        writer.write_ue(0);
        writer.write_ue(crop_right);
        writer.write_ue(0);
        writer.write_ue(crop_bottom);
    }
    // Default BT.709 studio-range config keeps `vui_parameters_present_flag`
    // false so historical bytes are unchanged; anything else emits a VUI
    // carrying `video_signal_type` + `colour_description` + timing.
    if color.is_bt709_limited() {
        writer.write_bit(false); // vui_parameters_present_flag
    } else {
        writer.write_bit(true); // vui_parameters_present_flag
        writer.write_bit(false); // aspect_ratio_info_present_flag
        writer.write_bit(false); // overscan_info_present_flag
        writer.write_bit(true); // video_signal_type_present_flag
        writer.write_bits(5, 3); // video_format: unspecified
        writer.write_bit(color.full_range); // video_full_range_flag
        writer.write_bit(true); // colour_description_present_flag
        writer.write_bits(u64::from(color.primaries), 8);
        writer.write_bits(u64::from(color.transfer), 8);
        writer.write_bits(u64::from(color.matrix), 8);
        writer.write_bit(false); // chroma_loc_info_present_flag
        writer.write_bit(true); // timing_info_present_flag
        writer.write_bits(u64::from(parameters.frame_rate.denominator), 32);
        writer.write_bits(
            u64::from(parameters.frame_rate.numerator).saturating_mul(2),
            32,
        );
        writer.write_bit(true); // fixed_frame_rate_flag
        writer.write_bit(false); // nal_hrd_parameters_present_flag
        writer.write_bit(false); // vcl_hrd_parameters_present_flag
        writer.write_bit(false); // pic_struct_present_flag
        writer.write_bit(false); // bitstream_restriction_flag
    }
    Ok(writer.finish_rbsp())
}

fn h264_pps(profile: VideoProfile) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_bit(profile != VideoProfile::H264Baseline);
    writer.write_bit(false);
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_bit(false);
    writer.write_bits(0, 2);
    writer.write_se(0);
    writer.write_se(0);
    writer.write_se(0);
    writer.write_bit(true);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.finish_rbsp()
}

pub fn h265_config(parameters: VideoParameters) -> Result<CodecConfig, CodecError> {
    h265_config_with_color(parameters, VideoColorInfo::default())
}

pub fn h265_config_with_color(
    parameters: VideoParameters,
    color: VideoColorInfo,
) -> Result<CodecConfig, CodecError> {
    validate_video(&parameters)?;
    if parameters.chroma == ChromaSubsampling::Yuv420
        && (!parameters.width.is_multiple_of(2) || !parameters.height.is_multiple_of(2))
    {
        return Err(CodecError::Invalid("4:2:0 H.265 requires even dimensions"));
    }
    let (profile_idc, bit_depth) = match parameters.profile {
        VideoProfile::H265Main => (1, 8),
        VideoProfile::H265Main10 => (2, 10),
        _ => return Err(CodecError::Invalid("profile is not H.265")),
    };
    if parameters.level > u8::MAX as u16 {
        return Err(CodecError::Invalid("H.265 level does not fit in a byte"));
    }
    let mut parameters = parameters;
    parameters.bit_depth = bit_depth;

    let vps_rbsp = h265_vps(&parameters, profile_idc);
    let sps_rbsp = h265_sps(&parameters, profile_idc, color)?;
    let pps_rbsp = h265_pps();
    let vps_nal = hevc_nal(32, &vps_rbsp);
    let sps_nal = hevc_nal(33, &sps_rbsp);
    let pps_nal = hevc_nal(34, &pps_rbsp);

    let mut bitstream_header = crate::bitstream::annexb_from_nal(&vps_nal);
    bitstream_header.extend_from_slice(&crate::bitstream::annexb_from_nal(&sps_nal));
    bitstream_header.extend_from_slice(&crate::bitstream::annexb_from_nal(&pps_nal));

    let mut codec_private = hvcc_header(
        profile_idc,
        parameters.level as u8,
        bit_depth,
        parameters.chroma,
    );
    for nal in [&vps_nal, &sps_nal, &pps_nal] {
        append_hvcc_array(&mut codec_private, nal)?;
    }

    Ok(CodecConfig {
        codec: Codec::Video(VideoCodec::H265),
        video: Some(parameters),
        audio: None,
        codec_private,
        bitstream_header,
    })
}

/// Builds an H.265 `CodecConfig` whose hvcC and bitstream header match the real
/// VPS/SPS/PPS emitted by an encoder. Falls back to the synthetic configuration
/// when the keyframe carries no parameter sets.
pub fn h265_config_from_keyframe(
    parameters: VideoParameters,
    keyframe_annexb: &[u8],
) -> Result<CodecConfig, CodecError> {
    let mut config = h265_config(parameters)?;
    if let Some((vps, sps, pps)) = hevc_annexb_parameter_sets(keyframe_annexb)? {
        let video = config
            .video
            .as_ref()
            .ok_or(CodecError::Invalid("missing H.265 parameters"))?;
        let (profile_idc, bit_depth) = match video.profile {
            VideoProfile::H265Main => (1, 8),
            VideoProfile::H265Main10 => (2, 10),
            _ => return Err(CodecError::Invalid("profile is not H.265")),
        };
        if video.level > u16::from(u8::MAX) {
            return Err(CodecError::Invalid("H.265 level does not fit in a byte"));
        }
        config.codec_private = hevc_hvcc_from_parameter_sets(
            &vps,
            &sps,
            &pps,
            profile_idc,
            video.level as u8,
            bit_depth,
            video.chroma,
        )?;
        let mut header = annexb_from_nal(&vps);
        header.extend_from_slice(&annexb_from_nal(&sps));
        header.extend_from_slice(&annexb_from_nal(&pps));
        config.bitstream_header = header;
    }
    Ok(config)
}

fn hevc_nal(nal_type: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut nal = vec![nal_type << 1, 1];
    nal.extend_from_slice(&crate::bitstream::escape_rbsp(rbsp));
    nal
}

fn h265_profile_tier_level(writer: &mut BitWriter, profile_idc: u8, level: u8) {
    writer.write_bits(0, 2);
    writer.write_bit(false);
    writer.write_bits(profile_idc as u64, 5);
    writer.write_bits(1_u64 << (31 - profile_idc.min(31)), 32);
    // Progressive, frame-only, no packed/interlaced content, remaining 44 bits zero.
    writer.write_bits(0x9000_0000_0000_u64, 48);
    writer.write_bits(level as u64, 8);
}

fn h265_vps(parameters: &VideoParameters, profile_idc: u8) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(0, 4);
    writer.write_bit(true);
    writer.write_bit(true);
    writer.write_bits(0, 6);
    writer.write_bits(0, 3);
    writer.write_bit(true);
    writer.write_bits(0xffff, 16);
    h265_profile_tier_level(&mut writer, profile_idc, parameters.level as u8);
    writer.write_bit(true); // vps_sub_layer_ordering_info_present_flag
    writer.write_ue(1); // vps_max_dec_pic_buffering_minus1
    writer.write_ue(0); // vps_max_num_reorder_pics
    writer.write_ue(0); // vps_max_latency_increase_plus1
    writer.write_bits(0, 6); // vps_max_layer_id
    writer.write_ue(0); // vps_num_layer_sets_minus1
    writer.write_bit(false); // vps_timing_info_present_flag
    writer.finish_rbsp()
}

fn h265_sps(
    parameters: &VideoParameters,
    profile_idc: u8,
    color: VideoColorInfo,
) -> Result<Vec<u8>, CodecError> {
    let mut writer = BitWriter::new();
    writer.write_bits(0, 4);
    writer.write_bits(0, 3);
    writer.write_bit(true);
    h265_profile_tier_level(&mut writer, profile_idc, parameters.level as u8);
    writer.write_ue(0);
    writer.write_ue(match parameters.chroma {
        ChromaSubsampling::Monochrome => 0,
        ChromaSubsampling::Yuv420 => 1,
        ChromaSubsampling::Yuv422 => 2,
        ChromaSubsampling::Yuv444 => 3,
    });
    // HEVC signals coded dimensions (multiples of the minimum coding block
    // size) plus a conformance window that crops back to the visible size.
    // The VA-API encoder uses 16-pixel alignment, so signal the same coded
    // size here; otherwise the driver sees a mismatched SPS and rejects the
    // stream.
    let coded_width = (parameters.width + 15) & !15;
    let coded_height = (parameters.height + 15) & !15;
    writer.write_ue(coded_width);
    writer.write_ue(coded_height);

    let (crop_unit_x, crop_unit_y) = match parameters.chroma {
        ChromaSubsampling::Yuv420 => (2, 2),
        ChromaSubsampling::Yuv422 => (2, 1),
        ChromaSubsampling::Yuv444 | ChromaSubsampling::Monochrome => (1, 1),
    };
    let right = (coded_width - parameters.width) / crop_unit_x;
    let bottom = (coded_height - parameters.height) / crop_unit_y;
    let conformance = right != 0 || bottom != 0;
    writer.write_bit(conformance);
    if conformance {
        writer.write_ue(0);
        writer.write_ue(right);
        writer.write_ue(0);
        writer.write_ue(bottom);
    }
    writer.write_ue(parameters.bit_depth.saturating_sub(8) as u32);
    writer.write_ue(parameters.bit_depth.saturating_sub(8) as u32);
    writer.write_ue(4); // log2_max_pic_order_cnt_lsb_minus4
    writer.write_bit(true); // sps_sub_layer_ordering_info_present_flag
    writer.write_ue(1); // sps_max_dec_pic_buffering_minus1
    writer.write_ue(0); // sps_max_num_reorder_pics
    writer.write_ue(0); // sps_max_latency_increase_plus1
    writer.write_ue(0); // log2_min_luma_coding_block_size_minus3
    writer.write_ue(3); // log2_diff_max_min_luma_coding_block_size
    writer.write_ue(0); // log2_min_luma_transform_block_size_minus2
    writer.write_ue(3); // log2_diff_max_min_luma_transform_block_size
    writer.write_ue(2); // max_transform_hierarchy_depth_inter
    writer.write_ue(2); // max_transform_hierarchy_depth_intra
    writer.write_bit(false); // scaling_list_enabled_flag
    writer.write_bit(true); // amp_enabled_flag
    writer.write_bit(true); // sample_adaptive_offset_enabled_flag
    writer.write_bit(false); // pcm_enabled_flag
    writer.write_ue(0); // num_short_term_ref_pic_sets
    writer.write_bit(false); // long_term_ref_pics_present_flag
    writer.write_bit(false); // sps_temporal_mvp_enabled_flag
    writer.write_bit(true); // strong_intra_smoothing_enabled_flag
                            // VUI: timing info, matching VAEncSequenceParameterBufferHEVC, plus colour
                            // description when it diverges from the BT.709 studio-range default.
    writer.write_bit(true); // vui_parameters_present_flag
    writer.write_bit(false); // aspect_ratio_info_present_flag
    writer.write_bit(false); // overscan_info_present_flag
    if color.is_bt709_limited() {
        writer.write_bit(false); // video_signal_type_present_flag
    } else {
        writer.write_bit(true); // video_signal_type_present_flag
        writer.write_bits(5, 3); // video_format: unspecified
        writer.write_bit(color.full_range); // video_full_range_flag
        writer.write_bit(true); // colour_description_present_flag
        writer.write_bits(u64::from(color.primaries), 8);
        writer.write_bits(u64::from(color.transfer), 8);
        writer.write_bits(u64::from(color.matrix), 8);
    }
    writer.write_bit(false); // chroma_loc_info_present_flag
    writer.write_bit(false); // neutral_chroma_indication_flag
    writer.write_bit(false); // field_seq_flag
    writer.write_bit(false); // frame_field_info_present_flag
    writer.write_bit(false); // default_display_window_flag
    writer.write_bit(true); // vui_timing_info_present_flag
    writer.write_bits(u64::from(parameters.frame_rate.denominator), 32);
    writer.write_bits(u64::from(parameters.frame_rate.numerator), 32);
    writer.write_bit(false); // vui_poc_proportional_to_timing_flag
    writer.write_bit(false); // vui_hrd_parameters_present_flag
    writer.write_bit(false); // bitstream_restriction_flag
    Ok(writer.finish_rbsp())
}

fn h265_pps() -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_ue(0); // pps_pic_parameter_set_id
    writer.write_ue(0); // pps_seq_parameter_set_id
    writer.write_bit(false); // dependent_slice_segments_enabled_flag
    writer.write_bit(false); // output_flag_present_flag
    writer.write_bits(0, 3); // num_extra_slice_header_bits
    writer.write_bit(false); // sign_data_hiding_enabled_flag
    writer.write_bit(false); // cabac_init_present_flag
    writer.write_ue(0); // num_ref_idx_l0_default_active_minus1
    writer.write_ue(0); // num_ref_idx_l1_default_active_minus1
    writer.write_se(0); // init_qp_minus26
    writer.write_bit(false); // constrained_intra_pred_flag
    writer.write_bit(false); // transform_skip_enabled_flag
    writer.write_bit(false); // cu_qp_delta_enabled_flag
    writer.write_se(0); // pps_cb_qp_offset
    writer.write_se(0); // pps_cr_qp_offset
    writer.write_bit(false); // pps_slice_chroma_qp_offsets_present_flag
    writer.write_bit(false); // weighted_pred_flag
    writer.write_bit(false); // weighted_bipred_flag
    writer.write_bit(false); // transquant_bypass_enabled_flag
    writer.write_bit(false); // tiles_enabled_flag
    writer.write_bit(false); // entropy_coding_sync_enabled_flag
    writer.write_bit(true); // pps_loop_filter_across_slices_enabled_flag
    writer.write_bit(false); // deblocking_filter_control_present_flag
    writer.write_bit(false); // pps_scaling_list_data_present_flag
    writer.write_bit(false); // lists_modification_present_flag
    writer.write_ue(0); // log2_parallel_merge_level_minus2
    writer.write_bit(false); // slice_segment_header_extension_present_flag
    writer.write_bit(false); // pps_extension_present_flag
    writer.finish_rbsp()
}

pub fn av1_config(parameters: VideoParameters) -> Result<CodecConfig, CodecError> {
    av1_config_with_color(parameters, VideoColorInfo::default())
}

pub fn av1_config_with_color(
    parameters: VideoParameters,
    color: VideoColorInfo,
) -> Result<CodecConfig, CodecError> {
    validate_video(&parameters)?;
    if parameters.level > 31 {
        return Err(CodecError::Invalid("AV1 seq_level_idx must be <= 31"));
    }
    let profile = match parameters.profile {
        VideoProfile::Av1Main => 0,
        VideoProfile::Av1High => 1,
        VideoProfile::Av1Professional => 2,
        _ => return Err(CodecError::Invalid("profile is not AV1")),
    };
    let sequence_header = av1_sequence_header(&parameters, profile, color);
    let obu_header = obu(1, &sequence_header)?;

    let high_bitdepth = u8::from(parameters.bit_depth > 8);
    let twelve_bit = u8::from(parameters.bit_depth == 12);
    let monochrome = u8::from(parameters.chroma == ChromaSubsampling::Monochrome);
    let (subsampling_x, subsampling_y) = match parameters.chroma {
        ChromaSubsampling::Monochrome => (1, 1),
        ChromaSubsampling::Yuv420 => (1, 1),
        ChromaSubsampling::Yuv422 => (1, 0),
        ChromaSubsampling::Yuv444 => (0, 0),
    };
    let mut codec_private = vec![
        0x81,
        (profile << 5) | parameters.level as u8,
        (high_bitdepth << 6)
            | (twelve_bit << 5)
            | (monochrome << 4)
            | (subsampling_x << 3)
            | (subsampling_y << 2),
        0,
    ];
    codec_private.extend_from_slice(&obu_header);

    Ok(CodecConfig {
        codec: Codec::Video(VideoCodec::Av1),
        video: Some(parameters),
        audio: None,
        codec_private,
        bitstream_header: obu_header,
    })
}

fn av1_sequence_header(
    parameters: &VideoParameters,
    profile: u8,
    color: VideoColorInfo,
) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(profile as u64, 3);
    writer.write_bit(false); // still_picture
    writer.write_bit(false); // reduced_still_picture_header
    writer.write_bit(false); // timing_info_present_flag
    writer.write_bit(false); // initial_display_delay_present_flag
    writer.write_bits(0, 5); // operating_points_cnt_minus_1
    writer.write_bits(0, 12); // operating_point_idc[0]
    writer.write_bits(parameters.level as u64, 5);
    // AV1 spec 5.5.1: seq_tier is present for operating points with
    // seq_level_idx > 7 (level 4.0 and above).
    if parameters.level > 7 {
        writer.write_bit(false); // seq_tier[0]
    }
    writer.write_bits(15, 4); // frame_width_bits_minus_1
    writer.write_bits(15, 4); // frame_height_bits_minus_1
    writer.write_bits(parameters.width.saturating_sub(1) as u64, 16);
    writer.write_bits(parameters.height.saturating_sub(1) as u64, 16);
    writer.write_bit(false); // frame_id_numbers_present_flag
    writer.write_bit(true); // use_128x128_superblock
    writer.write_bit(true); // enable_filter_intra
    writer.write_bit(true); // enable_intra_edge_filter
    writer.write_bit(true); // enable_interintra_compound
    writer.write_bit(true); // enable_masked_compound
    writer.write_bit(true); // enable_warped_motion
    writer.write_bit(true); // enable_dual_filter
    writer.write_bit(true); // enable_order_hint
    writer.write_bit(true); // enable_jnt_comp
    writer.write_bit(true); // enable_ref_frame_mvs
    writer.write_bit(true); // seq_choose_screen_content_tools
    writer.write_bit(true); // seq_choose_integer_mv
    writer.write_bits(7, 3); // order_hint_bits_minus_1
                             // Frame-level tools declared by the sequence header (spec 5.5.1 order).
    writer.write_bit(false); // enable_superres
    writer.write_bit(false); // enable_cdef
    writer.write_bit(false); // enable_restoration

    // color_config() for 8/10-bit; colour description follows the requested
    // metadata (BT.709 limited by default).
    writer.write_bit(parameters.bit_depth > 8);
    if profile == 2 && parameters.bit_depth > 8 {
        writer.write_bit(parameters.bit_depth == 12);
    }
    let monochrome = profile != 1 && parameters.chroma == ChromaSubsampling::Monochrome;
    if profile != 1 {
        writer.write_bit(monochrome);
    }
    writer.write_bit(true); // color_description_present_flag
    writer.write_bits(u64::from(color.primaries), 8);
    writer.write_bits(u64::from(color.transfer), 8);
    writer.write_bits(u64::from(color.matrix), 8);
    writer.write_bit(color.full_range); // color_range
                                        // chroma_sample_position is present only for non-monochrome 4:2:0 streams
                                        // (profile 0, or profile 2 at 12-bit with 4:2:0 subsampling).
    let subsampling_420 = !monochrome
        && match profile {
            0 => true,
            1 => false,
            _ => parameters.bit_depth == 12 && parameters.chroma == ChromaSubsampling::Yuv420,
        };
    if subsampling_420 {
        writer.write_bits(0, 2); // chroma_sample_position: unknown
    }
    if monochrome {
        // AV1 infers 4:2:0 subsampling for monochrome and omits
        // separate_uv_delta_q.
    } else {
        match profile {
            0 | 1 => {
                // Profile 0 is fixed to 4:2:0 and profile 1 to 4:4:4.
            }
            _ => {
                if parameters.bit_depth == 12 {
                    let subsampling_x = parameters.chroma != ChromaSubsampling::Yuv444;
                    writer.write_bit(subsampling_x);
                    if subsampling_x {
                        writer.write_bit(parameters.chroma == ChromaSubsampling::Yuv420);
                    }
                }
            }
        }
        writer.write_bit(false); // separate_uv_delta_q
    }
    writer.write_bit(false); // film_grain_params_present
    writer.finish_rbsp()
}

pub fn av1_temporal_delimiter() -> Result<Vec<u8>, CodecError> {
    obu(2, &[])
}

pub fn vp9_config(parameters: VideoParameters) -> Result<CodecConfig, CodecError> {
    validate_video(&parameters)?;
    let profile = match parameters.profile {
        VideoProfile::Vp9Profile0 => 0,
        VideoProfile::Vp9Profile1 => 1,
        VideoProfile::Vp9Profile2 => 2,
        VideoProfile::Vp9Profile3 => 3,
        _ => return Err(CodecError::Invalid("profile is not VP9")),
    };
    let chroma = match parameters.chroma {
        ChromaSubsampling::Monochrome => 0,
        ChromaSubsampling::Yuv420 => 1,
        ChromaSubsampling::Yuv422 => 2,
        ChromaSubsampling::Yuv444 => 3,
    };
    let mut codec_private = vec![
        1,
        0,
        0,
        0,
        profile,
        parameters.level.min(u8::MAX as u16) as u8,
        parameters.bit_depth,
        chroma,
        0,
        1,
        1,
        1,
        0,
        0,
    ];
    // vpcC is a FullBox payload; the muxer is responsible for the box header.
    codec_private.shrink_to_fit();

    Ok(CodecConfig {
        codec: Codec::Video(VideoCodec::Vp9),
        video: Some(parameters),
        audio: None,
        codec_private,
        bitstream_header: Vec::new(),
    })
}

pub fn vp9_uncompressed_keyframe_header(
    parameters: &VideoParameters,
) -> Result<Vec<u8>, CodecError> {
    validate_video(parameters)?;
    let profile = match parameters.profile {
        VideoProfile::Vp9Profile0 => 0_u8,
        VideoProfile::Vp9Profile1 => 1,
        VideoProfile::Vp9Profile2 => 2,
        VideoProfile::Vp9Profile3 => 3,
        _ => return Err(CodecError::Invalid("profile is not VP9")),
    };
    let mut writer = BitWriter::new();
    writer.write_bits(2, 2);
    writer.write_bits((profile & 1) as u64, 1);
    writer.write_bits((profile >> 1) as u64, 1);
    if profile == 3 {
        writer.write_bit(false);
    }
    writer.write_bit(false); // show_existing_frame
    writer.write_bit(false); // frame_type = KEY_FRAME
    writer.write_bit(true); // show_frame
    writer.write_bit(true); // error_resilient_mode
    writer.write_bits(0x498342, 24);
    writer.write_bits(1, 3); // color_space: BT.601
    writer.write_bit(false); // color_range: limited
    if profile == 1 || profile == 3 {
        writer.write_bit(true); // subsampling_x
        writer.write_bit(true); // subsampling_y
    }
    if profile >= 2 {
        writer.write_bits(
            match parameters.bit_depth {
                8 => 0,
                10 => 1,
                12 => 2,
                _ => return Err(CodecError::Invalid("VP9 bit depth must be 8, 10 or 12")),
            },
            4,
        );
    }
    writer.write_bits(parameters.width.saturating_sub(1) as u64, 16);
    writer.write_bits(parameters.height.saturating_sub(1) as u64, 16);
    writer.write_bit(false); // render_and_frame_size_different
                             // Key frames refresh all reference slots; refresh_frame_flags is inferred.
    writer.write_bits(0, 6); // loop_filter_level
    writer.write_bits(0, 3); // loop_filter_sharpness
    writer.write_bit(false); // mode_ref_delta_enabled
    writer.write_bits(0, 8); // base_q_idx
    writer.write_bit(false); // delta_q_y_dc present
    writer.write_bit(false); // delta_q_uv_dc present
    writer.write_bit(false); // segmentation_enabled
    writer.write_bits(0, 16); // header_size_in_bytes (no compressed header)
    let bytes = writer.finish();
    if bytes.len() < 3 {
        return Err(CodecError::Invalid("VP9 header is unexpectedly short"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitstream::{annexb_nal, annexb_to_length_prefixed, split_annex_b, BitReader};
    use crate::FrameRate;

    #[test]
    fn h264_parameter_sets_and_avcc_are_generated() {
        let config = h264_config(VideoParameters::new(
            VideoCodec::H264,
            1920,
            1080,
            FrameRate::fps(60),
        ))
        .unwrap();
        assert!(config.codec_private.starts_with(&[1, 100, 0, 41, 0xff]));
        let nals = split_annex_b(&config.bitstream_header).unwrap();
        assert_eq!(nals.len(), 2);
        assert_eq!(nals[0][0] & 0x1f, 7);
        assert_eq!(nals[1][0] & 0x1f, 8);
        assert!(!annexb_to_length_prefixed(&config.bitstream_header, 4)
            .unwrap()
            .is_empty());
        // The avcC must embed complete NAL units (headers included), not raw RBSP.
        assert_eq!(
            &config.codec_private[6..8],
            &(nals[0].len() as u16).to_be_bytes()
        );
        assert_eq!(&config.codec_private[8..8 + nals[0].len()], nals[0]);
        let pps_offset = 8 + nals[0].len();
        assert_eq!(config.codec_private[pps_offset], 1);
        assert_eq!(
            &config.codec_private[pps_offset + 1..pps_offset + 3],
            &(nals[1].len() as u16).to_be_bytes()
        );
        assert_eq!(&config.codec_private[pps_offset + 3..], nals[1]);
    }

    #[test]
    fn h264_avcc_tracks_real_encoder_parameter_sets() {
        let parameters = VideoParameters::new(VideoCodec::H264, 1920, 1080, FrameRate::fps(60));
        let generated = h264_config(parameters.clone()).unwrap();
        let (sps, pps) = h264_annexb_parameter_sets(&generated.bitstream_header)
            .unwrap()
            .unwrap();
        assert_eq!(
            h264_avcc_from_parameter_sets(&sps, &pps).unwrap(),
            generated.codec_private
        );

        // Simulate a driver emitting its own SPS/PPS inside the IDR access unit.
        let mut real_sps = sps.clone();
        real_sps[3] = 0x28; // level_idc = 4.0 instead of 4.1
        let real_pps = pps.clone();
        let mut keyframe = annexb_from_nal(&real_sps);
        keyframe.extend_from_slice(&annexb_from_nal(&real_pps));
        keyframe.extend_from_slice(&annexb_nal(&[0x65], &[0x88, 0x84]));
        let derived = h264_config_from_keyframe(parameters.clone(), &keyframe).unwrap();
        assert_eq!(
            &derived.codec_private[1..4],
            &[real_sps[1], real_sps[2], real_sps[3]]
        );
        assert_ne!(derived.codec_private, generated.codec_private);
        assert_eq!(&derived.bitstream_header[..4], &[0, 0, 0, 1]);
        let (derived_sps, derived_pps) = h264_annexb_parameter_sets(&derived.bitstream_header)
            .unwrap()
            .unwrap();
        assert_eq!(derived_sps, real_sps);
        assert_eq!(derived_pps, real_pps);

        // A keyframe without parameter sets keeps the synthetic fallback.
        let bare = annexb_nal(&[0x65], &[0x88, 0x84]);
        let fallback = h264_config_from_keyframe(parameters, &bare).unwrap();
        assert_eq!(fallback.codec_private, generated.codec_private);
    }

    #[test]
    fn h264_avcc_rejects_malformed_parameter_sets() {
        assert!(h264_avcc_from_parameter_sets(&[0x68, 0xee, 0x3c, 0x80], &[0x68, 0xee]).is_err());
        assert!(h264_avcc_from_parameter_sets(&[0x67, 0x64], &[0x68, 0xee]).is_err());
        assert!(h264_avcc_from_parameter_sets(&[0x67, 0x64, 0x00, 0x29], &[0x67]).is_err());
    }

    #[test]
    fn h265_vps_sps_pps_and_hvcc_are_generated() {
        let config = h265_config(VideoParameters::new(
            VideoCodec::H265,
            1280,
            720,
            FrameRate::fps(30),
        ))
        .unwrap();
        let nals = split_annex_b(&config.bitstream_header).unwrap();
        assert_eq!(nals.len(), 3);
        assert_eq!(nals[0][0] >> 1, 32);
        assert_eq!(nals[1][0] >> 1, 33);
        assert_eq!(nals[2][0] >> 1, 34);
        assert_eq!(config.codec_private[0], 1);
        assert_eq!(config.codec_private[22], 3);
    }

    #[test]
    fn h265_hvcc_tracks_real_encoder_parameter_sets() {
        let parameters = VideoParameters::new(VideoCodec::H265, 1920, 1080, FrameRate::fps(60));
        let generated = h265_config(parameters.clone()).unwrap();
        let (vps, sps, pps) = hevc_annexb_parameter_sets(&generated.bitstream_header)
            .unwrap()
            .unwrap();
        let rebuilt =
            hevc_hvcc_from_parameter_sets(&vps, &sps, &pps, 1, 120, 8, ChromaSubsampling::Yuv420)
                .unwrap();
        assert_eq!(rebuilt, generated.codec_private);

        // Simulate a driver emitting its own VPS/SPS/PPS inside the IDR access unit.
        let mut real_sps = sps.clone();
        real_sps[2] ^= 0x01;
        let mut keyframe = annexb_from_nal(&vps);
        keyframe.extend_from_slice(&annexb_from_nal(&real_sps));
        keyframe.extend_from_slice(&annexb_from_nal(&pps));
        keyframe.extend_from_slice(&crate::bitstream::annexb_nal(&[0x26, 0x01], &[0x80]));
        let derived = h265_config_from_keyframe(parameters.clone(), &keyframe).unwrap();
        assert_ne!(derived.codec_private, generated.codec_private);
        assert_eq!(&derived.bitstream_header[..4], &[0, 0, 0, 1]);
        let (derived_vps, derived_sps, derived_pps) =
            hevc_annexb_parameter_sets(&derived.bitstream_header)
                .unwrap()
                .unwrap();
        assert_eq!(derived_vps, vps);
        assert_eq!(derived_sps, real_sps);
        assert_eq!(derived_pps, pps);
        assert!(derived
            .codec_private
            .windows(real_sps.len())
            .any(|window| window == real_sps.as_slice()));

        // A keyframe without parameter sets keeps the synthetic fallback.
        let bare = crate::bitstream::annexb_nal(&[0x26, 0x01], &[0x80]);
        let fallback = h265_config_from_keyframe(parameters, &bare).unwrap();
        assert_eq!(fallback.codec_private, generated.codec_private);
    }

    #[test]
    fn hevc_hvcc_rejects_malformed_parameter_sets() {
        let vps = [0x40, 0x01, 0x0c];
        let sps = [0x42, 0x01, 0x01];
        let pps = [0x44, 0x01, 0xc1];
        assert!(hevc_hvcc_from_parameter_sets(
            &sps,
            &sps,
            &pps,
            1,
            120,
            8,
            ChromaSubsampling::Yuv420
        )
        .is_err());
        assert!(hevc_hvcc_from_parameter_sets(
            &vps,
            &vps,
            &pps,
            1,
            120,
            8,
            ChromaSubsampling::Yuv420
        )
        .is_err());
        assert!(hevc_hvcc_from_parameter_sets(
            &vps,
            &sps,
            &sps,
            1,
            120,
            8,
            ChromaSubsampling::Yuv420
        )
        .is_err());
        assert!(hevc_hvcc_from_parameter_sets(
            &[0x40],
            &sps,
            &pps,
            1,
            120,
            8,
            ChromaSubsampling::Yuv420
        )
        .is_err());
    }

    #[test]
    fn av1_sequence_header_and_vp9_config_are_generated() {
        let av1 = av1_config(VideoParameters::new(
            VideoCodec::Av1,
            1920,
            1080,
            FrameRate::fps(60),
        ))
        .unwrap();
        assert_eq!(av1.bitstream_header[0] & 0x78, 1 << 3);
        assert_eq!(av1.codec_private[0], 0x81);
        assert!(!av1_temporal_delimiter().unwrap().is_empty());

        let vp9 = vp9_config(VideoParameters::new(
            VideoCodec::Vp9,
            1280,
            720,
            FrameRate::fps(30),
        ))
        .unwrap();
        assert_eq!(vp9.codec_private[0], 1);
        assert!(
            !vp9_uncompressed_keyframe_header(vp9.video.as_ref().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    /// Walks an H.264 SPS RBSP (NAL header stripped, emulation prevention
    /// removed) up to the VUI and returns `(vui_present, video_signal_type,
    /// full_range, colour_description, primaries, transfer, matrix,
    /// timing_flag, timing_num_units, timing_time_scale)`.
    fn parse_h264_sps_vui(sps_nal: &[u8]) -> (bool, bool, bool, bool, u8, u8, u8, bool, u32, u32) {
        let rbsp = crate::bitstream::unescape_rbsp(&sps_nal[1..]).unwrap();
        let mut r = BitReader::new(&rbsp);
        assert_eq!(r.read_bits(8).unwrap(), sps_nal[1] as u64); // profile_idc
        let _compat = r.read_bits(8).unwrap();
        let _level = r.read_bits(8).unwrap();
        let _sps_id = r.read_ue().unwrap();
        // VideoParameters::new always selects High profile (100) for H.264, so
        // the chroma/bit-depth extension block is present.
        assert_eq!(sps_nal[1], 100);
        let _chroma = r.read_ue().unwrap();
        let _luma_depth = r.read_ue().unwrap();
        let _chroma_depth = r.read_ue().unwrap();
        let _transform_bypass = r.read_bit().unwrap();
        let _scaling = r.read_bit().unwrap();
        let _log2_max_frame_num = r.read_ue().unwrap();
        let _poc_type = r.read_ue().unwrap();
        assert_eq!(r.read_ue().unwrap(), 0); // log2_max_pic_order_cnt_lsb_minus4 (pic_order_cnt_type == 0)
        let _max_refs = r.read_ue().unwrap();
        let _gaps = r.read_bit().unwrap();
        let _width_mbs = r.read_ue().unwrap();
        let _height_map_units = r.read_ue().unwrap();
        let frame_mbs_only = r.read_bit().unwrap();
        assert!(frame_mbs_only);
        let _direct_8x8 = r.read_bit().unwrap();
        if r.read_bit().unwrap() {
            for _ in 0..4 {
                let _ = r.read_ue().unwrap();
            }
        }
        let vui_present = r.read_bit().unwrap();
        if !vui_present {
            return (false, false, false, false, 0, 0, 0, false, 0, 0);
        }
        let _aspect = r.read_bit().unwrap();
        let _overscan = r.read_bit().unwrap();
        let signal_type = r.read_bit().unwrap();
        let mut full_range = false;
        let mut description = false;
        let (mut p, mut t, mut m) = (0, 0, 0);
        if signal_type {
            assert_eq!(r.read_bits(3).unwrap(), 5); // video_format
            full_range = r.read_bit().unwrap();
            description = r.read_bit().unwrap();
            if description {
                p = r.read_bits(8).unwrap() as u8;
                t = r.read_bits(8).unwrap() as u8;
                m = r.read_bits(8).unwrap() as u8;
            }
        }
        if r.read_bit().unwrap() {
            let _ = r.read_bits(16).unwrap();
            let _ = r.read_bits(16).unwrap();
        }
        let mut timing = false;
        let mut time_scale = 0_u32;
        let mut num_units = 0_u32;
        if r.read_bit().unwrap() {
            timing = true;
            num_units = r.read_bits(32).unwrap() as u32;
            time_scale = r.read_bits(32).unwrap() as u32;
            let _fixed = r.read_bit().unwrap();
        }
        (
            true,
            signal_type,
            full_range,
            description,
            p,
            t,
            m,
            timing,
            num_units,
            time_scale,
        )
    }

    #[test]
    fn h264_default_keeps_vui_off_and_color_emits_vui() {
        let parameters = VideoParameters::new(VideoCodec::H264, 1920, 1080, FrameRate::fps(60));
        let default = h264_config(parameters.clone()).unwrap();
        let default_sps = &split_annex_b(&default.bitstream_header).unwrap()[0];
        let (vui, ..) = parse_h264_sps_vui(default_sps);
        assert!(
            !vui,
            "BT.709 limited must keep historical bytes without VUI"
        );

        let pq =
            h264_config_with_color(parameters.clone(), VideoColorInfo::BT2020_PQ_LIMITED).unwrap();
        let pq_sps = &split_annex_b(&pq.bitstream_header).unwrap()[0];
        let (vui, signal, range, desc, p, t, m, timing, num, scale) = parse_h264_sps_vui(pq_sps);
        assert!(vui && signal && desc && timing);
        assert!(!range); // studio range
        assert_eq!((p, t, m), (9, 16, 9));
        assert_eq!(num, 1);
        assert_eq!(scale, 120); // frame_rate 60/1 -> time_scale = 2 * fps

        let full = h264_config_with_color(parameters, VideoColorInfo::BT709_FULL).unwrap();
        let full_sps = &split_annex_b(&full.bitstream_header).unwrap()[0];
        let (vui, _signal, range, desc, p, t, m, ..) = parse_h264_sps_vui(full_sps);
        assert!(vui && desc);
        assert!(range);
        assert_eq!((p, t, m), (1, 1, 1));
        assert_ne!(full.bitstream_header, default.bitstream_header);
    }

    /// Walks an H.265 SPS RBSP up to the VUI and returns `(video_signal_type,
    /// full_range, colour_description, primaries, transfer, matrix)`.
    fn parse_h265_sps_vui(sps_nal: &[u8]) -> (bool, bool, bool, u8, u8, u8) {
        let rbsp = crate::bitstream::unescape_rbsp(&sps_nal[2..]).unwrap();
        let mut r = BitReader::new(&rbsp);
        let _vps_id = r.read_bits(4).unwrap();
        let _max_sub_layers = r.read_bits(3).unwrap();
        let _temporal_id = r.read_bit().unwrap();
        // profile_tier_level: general profile/tier/level block.
        let _general_profile_space = r.read_bits(2).unwrap();
        let _tier = r.read_bit().unwrap();
        let _profile_idc = r.read_bits(5).unwrap();
        let _compat = r.read_bits(32).unwrap();
        let _constraints = r.read_bits(48).unwrap();
        let _level_idc = r.read_bits(8).unwrap();
        // No sub-layers are ever signaled in sps_max_sub_layers_minus1 > 0
        // since h265_sps writes 0 for it, so the sub-layer loop is skipped.
        let _sps_id = r.read_ue().unwrap();
        let _chroma_format = r.read_ue().unwrap();
        let _width = r.read_ue().unwrap();
        let _height = r.read_ue().unwrap();
        if r.read_bit().unwrap() {
            for _ in 0..4 {
                let _ = r.read_ue().unwrap();
            }
        }
        let _bit_depth_luma = r.read_ue().unwrap();
        let _bit_depth_chroma = r.read_ue().unwrap();
        let _log2_max_poc = r.read_ue().unwrap();
        let _sub_layer_ordering = r.read_bit().unwrap();
        // h265_sps always writes one sub-layer ordering entry.
        let _max_dec_pic_buffering = r.read_ue().unwrap();
        let _max_reorder = r.read_ue().unwrap();
        let _max_latency = r.read_ue().unwrap();
        let _log2_min_cb = r.read_ue().unwrap();
        let _log2_diff_cb = r.read_ue().unwrap();
        let _log2_min_tb = r.read_ue().unwrap();
        let _log2_diff_tb = r.read_ue().unwrap();
        let _max_transform_depth_inter = r.read_ue().unwrap();
        let _max_transform_depth_intra = r.read_ue().unwrap();
        assert!(!r.read_bit().unwrap()); // scaling_list_enabled_flag
        let _amp = r.read_bit().unwrap();
        let _sao = r.read_bit().unwrap();
        assert!(!r.read_bit().unwrap()); // pcm_enabled_flag
        let _num_short_term_ref_pic_sets = r.read_ue().unwrap();
        assert!(!r.read_bit().unwrap()); // long_term_ref_pics_present_flag
        assert!(!r.read_bit().unwrap()); // sps_temporal_mvp_enabled_flag
        assert!(r.read_bit().unwrap()); // strong_intra_smoothing_enabled_flag
        let vui_present = r.read_bit().unwrap();
        assert!(vui_present, "H.265 SPS always carries a VUI (timing info)");
        assert!(!r.read_bit().unwrap()); // aspect_ratio_info_present_flag
        assert!(!r.read_bit().unwrap()); // overscan_info_present_flag
        let signal_type = r.read_bit().unwrap();
        let mut full_range = false;
        let mut description = false;
        let (mut p, mut t, mut m) = (0, 0, 0);
        if signal_type {
            assert_eq!(r.read_bits(3).unwrap(), 5); // video_format
            full_range = r.read_bit().unwrap();
            description = r.read_bit().unwrap();
            if description {
                p = r.read_bits(8).unwrap() as u8;
                t = r.read_bits(8).unwrap() as u8;
                m = r.read_bits(8).unwrap() as u8;
            }
        }
        (signal_type, full_range, description, p, t, m)
    }

    #[test]
    fn h265_default_keeps_color_off_and_color_emits_vui() {
        let parameters = VideoParameters::new(VideoCodec::H265, 1920, 1080, FrameRate::fps(60));
        let default = h265_config(parameters.clone()).unwrap();
        let sps = &split_annex_b(&default.bitstream_header).unwrap()[1];
        assert_eq!(parse_h265_sps_vui(sps), (false, false, false, 0, 0, 0));

        let hlg =
            h265_config_with_color(parameters.clone(), VideoColorInfo::BT2020_HLG_LIMITED).unwrap();
        let hlg_sps = &split_annex_b(&hlg.bitstream_header).unwrap()[1];
        assert_eq!(parse_h265_sps_vui(hlg_sps), (true, false, true, 9, 18, 9));

        let full = h265_config_with_color(parameters, VideoColorInfo::BT709_FULL).unwrap();
        let full_sps = &split_annex_b(&full.bitstream_header).unwrap()[1];
        assert_eq!(parse_h265_sps_vui(full_sps), (true, true, true, 1, 1, 1));
        assert_ne!(full.bitstream_header, default.bitstream_header);
    }

    /// Parses only the AV1 `color_config()` fields from a sequence header OBU
    /// payload, walking the exact writer field order.
    fn parse_av1_color_config(payload: &[u8]) -> (u8, u8, u8, bool) {
        let mut r = BitReader::new(payload);
        let _profile = r.read_bits(3).unwrap();
        assert!(!r.read_bit().unwrap()); // still_picture
        assert!(!r.read_bit().unwrap()); // reduced_still_picture_header
        assert!(!r.read_bit().unwrap()); // timing_info_present_flag
        assert!(!r.read_bit().unwrap()); // initial_display_delay_present_flag
        assert_eq!(r.read_bits(5).unwrap(), 0); // operating_points_cnt_minus_1
        assert_eq!(r.read_bits(12).unwrap(), 0); // operating_point_idc[0]
        let _level = r.read_bits(5).unwrap();
        // level 8 > 7 -> seq_tier present (one bit)
        let _tier = r.read_bit().unwrap();
        assert_eq!(r.read_bits(4).unwrap(), 15); // frame_width_bits_minus_1
        assert_eq!(r.read_bits(4).unwrap(), 15); // frame_height_bits_minus_1
        let _width = r.read_bits(16).unwrap();
        let _height = r.read_bits(16).unwrap();
        assert!(!r.read_bit().unwrap()); // frame_id_numbers_present_flag
                                         // Sequence tool flags: 128x128 superblock, filter intra, intra edge
                                         // filter, interintra, masked compound, warped motion, dual filter,
                                         // order hint, jnt comp, ref frame mvs, screen content tools, integer mv
        for _ in 0..12 {
            let _ = r.read_bit().unwrap();
        }
        assert_eq!(r.read_bits(3).unwrap(), 7); // order_hint_bits_minus_1
        assert!(!r.read_bit().unwrap()); // enable_superres
        assert!(!r.read_bit().unwrap()); // enable_cdef
        assert!(!r.read_bit().unwrap()); // enable_restoration
        let high_bitdepth = r.read_bit().unwrap();
        assert!(!high_bitdepth); // 8-bit
                                 // profile 0, 8-bit -> monochrome bit is present and false
        assert!(!r.read_bit().unwrap()); // monochrome
        assert!(r.read_bit().unwrap()); // color_description_present_flag
        let p = r.read_bits(8).unwrap() as u8;
        let t = r.read_bits(8).unwrap() as u8;
        let m = r.read_bits(8).unwrap() as u8;
        let range = r.read_bit().unwrap();
        // 4:2:0 non-monochrome -> chroma_sample_position (2 bits, unknown)
        assert_eq!(r.read_bits(2).unwrap(), 0);
        assert!(!r.read_bit().unwrap()); // separate_uv_delta_q
        assert!(!r.read_bit().unwrap()); // film_grain_params_present
        (p, t, m, range)
    }

    #[test]
    fn av1_sequence_header_color_config_is_conformant() {
        let parameters = VideoParameters::new(VideoCodec::Av1, 1920, 1080, FrameRate::fps(60));
        let default = av1_config(parameters.clone()).unwrap();
        // OBU header is 2 bytes (type 1, has_size_field): byte 0 flags + byte 1
        // LEB128 size. The sequence header payload is 121 bits -> 16 bytes.
        let obu_header_len = 2;
        assert_eq!(default.bitstream_header.len(), obu_header_len + 16);
        assert_eq!(
            parse_av1_color_config(&default.bitstream_header[obu_header_len..]),
            (1, 1, 1, false)
        );

        let pq =
            av1_config_with_color(parameters.clone(), VideoColorInfo::BT2020_PQ_LIMITED).unwrap();
        assert_eq!(
            parse_av1_color_config(&pq.bitstream_header[obu_header_len..]),
            (9, 16, 9, false)
        );

        let full = av1_config_with_color(parameters, VideoColorInfo::BT709_FULL).unwrap();
        assert_eq!(
            parse_av1_color_config(&full.bitstream_header[obu_header_len..]),
            (1, 1, 1, true)
        );
        assert_ne!(full.bitstream_header, default.bitstream_header);
    }
}
