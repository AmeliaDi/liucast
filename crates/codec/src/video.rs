use alloc::vec;
use alloc::vec::Vec;

use crate::bitstream::{annexb_nal, obu, BitWriter};
use crate::{
    ChromaSubsampling, Codec, CodecConfig, CodecError, VideoCodec, VideoParameters, VideoProfile,
};

pub fn video_config(parameters: VideoParameters) -> Result<CodecConfig, CodecError> {
    // TODO(opt-hw): parameter-set generation is bit-oriented and mostly cold.
    // Keep it scalar unless profiling shows header churn; prefer byte-aligned
    // SIMD Exp-Golomb writers only if the target supports them with a fallback.
    match parameters.codec {
        VideoCodec::H264 => h264_config(parameters),
        VideoCodec::H265 => h265_config(parameters),
        VideoCodec::Av1 => av1_config(parameters),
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
    let sps_rbsp = h264_sps(&parameters, profile_idc, compatibility)?;
    let pps_rbsp = h264_pps(parameters.profile);
    let mut bitstream_header = annexb_nal(&[0x67], &sps_rbsp);
    bitstream_header.extend_from_slice(&annexb_nal(&[0x68], &pps_rbsp));

    let mut codec_private = vec![
        1,
        profile_idc,
        compatibility,
        parameters.level as u8,
        0xff,
        0xe1,
    ];
    codec_private.extend_from_slice(&(sps_rbsp.len() as u16).to_be_bytes());
    codec_private.extend_from_slice(&sps_rbsp);
    codec_private.push(1);
    codec_private.extend_from_slice(&(pps_rbsp.len() as u16).to_be_bytes());
    codec_private.extend_from_slice(&pps_rbsp);

    Ok(CodecConfig {
        codec: Codec::Video(VideoCodec::H264),
        video: Some(parameters),
        audio: None,
        codec_private,
        bitstream_header,
    })
}

fn h264_sps(
    parameters: &VideoParameters,
    profile_idc: u8,
    compatibility: u8,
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
    writer.write_bit(false); // vui_parameters_present_flag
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
    let sps_rbsp = h265_sps(&parameters, profile_idc)?;
    let pps_rbsp = h265_pps();
    let vps_nal = hevc_nal(32, &vps_rbsp);
    let sps_nal = hevc_nal(33, &sps_rbsp);
    let pps_nal = hevc_nal(34, &pps_rbsp);

    let mut bitstream_header = crate::bitstream::annexb_from_nal(&vps_nal);
    bitstream_header.extend_from_slice(&crate::bitstream::annexb_from_nal(&sps_nal));
    bitstream_header.extend_from_slice(&crate::bitstream::annexb_from_nal(&pps_nal));

    let mut codec_private = vec![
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
        parameters.level as u8,
        0xf0,
        0x00,
        0xfc,
        0xfc | match parameters.chroma {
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
    ];
    for (nal_type, nal) in [(32, &vps_nal), (33, &sps_nal), (34, &pps_nal)] {
        codec_private.push(0x80 | nal_type);
        codec_private.extend_from_slice(&1_u16.to_be_bytes());
        codec_private.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        codec_private.extend_from_slice(nal);
    }

    Ok(CodecConfig {
        codec: Codec::Video(VideoCodec::H265),
        video: Some(parameters),
        audio: None,
        codec_private,
        bitstream_header,
    })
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
    writer.write_bit(true);
    writer.write_ue(1);
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_bits(0, 6);
    writer.write_ue(0);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.finish_rbsp()
}

fn h265_sps(parameters: &VideoParameters, profile_idc: u8) -> Result<Vec<u8>, CodecError> {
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
    writer.write_ue(parameters.width);
    writer.write_ue(parameters.height);

    let ctu_size = 64_u32;
    let crop_unit_x = if parameters.chroma == ChromaSubsampling::Yuv420 {
        2
    } else {
        1
    };
    let crop_unit_y = if parameters.chroma == ChromaSubsampling::Yuv420 {
        2
    } else {
        1
    };
    let right = (ctu_size - parameters.width % ctu_size) % ctu_size / crop_unit_x;
    let bottom = (ctu_size - parameters.height % ctu_size) % ctu_size / crop_unit_y;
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
    writer.write_ue(4);
    writer.write_bit(true);
    writer.write_ue(1);
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_ue(3);
    writer.write_ue(0);
    writer.write_ue(3);
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_bit(true);
    writer.write_bit(false);
    writer.write_ue(0);
    writer.write_bit(false);
    writer.write_bit(true);
    writer.write_bit(true);
    writer.write_bit(false);
    writer.write_bit(false);
    Ok(writer.finish_rbsp())
}

fn h265_pps() -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_bits(0, 3);
    writer.write_bit(true);
    writer.write_bit(false);
    writer.write_ue(0);
    writer.write_ue(0);
    writer.write_se(0);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_se(0);
    writer.write_se(0);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_bit(true);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.write_ue(0);
    writer.write_bit(false);
    writer.write_bit(false);
    writer.finish_rbsp()
}

pub fn av1_config(parameters: VideoParameters) -> Result<CodecConfig, CodecError> {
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
    let sequence_header = av1_sequence_header(&parameters, profile);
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

fn av1_sequence_header(parameters: &VideoParameters, profile: u8) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(profile as u64, 3);
    writer.write_bit(false); // still_picture
    writer.write_bit(false); // reduced_still_picture_header
    writer.write_bit(false); // timing_info_present_flag
    writer.write_bit(false); // initial_display_delay_present_flag
    writer.write_bits(0, 5); // operating_points_cnt_minus_1
    writer.write_bits(0, 12); // operating_point_idc[0]
    writer.write_bits(parameters.level as u64, 5);
    if parameters.level > 2 {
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

    // color_config() for 8/10-bit, BT.709, limited range.
    writer.write_bit(parameters.bit_depth > 8);
    if profile == 2 && parameters.bit_depth > 8 {
        writer.write_bit(parameters.bit_depth == 12);
    }
    let monochrome = profile != 1 && parameters.chroma == ChromaSubsampling::Monochrome;
    if profile != 1 {
        writer.write_bit(monochrome);
    }
    writer.write_bit(true); // color_description_present_flag
    writer.write_bits(1, 8); // BT.709 primaries
    writer.write_bits(1, 8); // BT.709 transfer
    writer.write_bits(1, 8); // BT.709 matrix
    writer.write_bit(false); // color_range: limited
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
    use crate::bitstream::{annexb_to_length_prefixed, split_annex_b};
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
}
