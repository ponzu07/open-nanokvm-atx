//! 回路はスライスしか書かないので、SPSとPPS(H.265ではVPSも)はここで作る。
//! 値は、回路が書くスライスヘッダーの形式に合わせてある。
//!
//! H.265の分はonekvm-video-ax630c(<https://github.com/onekvm/onekvm-video-ax630c>)の
//! third_party/vcenc-ewl/vcenc_hevc_header.h(MIT)による。

use crate::{CABAC, Codec};

/// SPSで宣言する参照フレームの数
const REFERENCES: u32 = 2;

/// H.264の表A-1から、level_idc、1秒あたりのMB数の上限、1フレームのMB数の上限
const LEVELS: [(u32, u32, u32); 11] = [
    (30, 40_500, 1_620),
    (31, 108_000, 3_600),
    (32, 216_000, 5_120),
    (40, 245_760, 8_192),
    (42, 522_240, 8_704),
    (50, 589_824, 22_080),
    (51, 983_040, 36_864),
    (52, 2_073_600, 36_864),
    (60, 4_177_920, 139_264),
    (61, 8_355_840, 139_264),
    (62, 16_711_680, 139_264),
];

/// H.265の表A.8から、general_level_idc、1秒あたりの画素数の上限、1フレームの画素数の上限
const H265_LEVELS: [(u32, u64, u32); 5] = [
    (123, 133_693_440, 2_228_224),
    (150, 267_386_880, 8_912_896),
    (153, 534_773_760, 8_912_896),
    (156, 1_069_547_520, 8_912_896),
    (180, 1_069_547_520, 35_651_584),
];

/// IDRの前に付けるSPSとPPS。H.265ではVPSも付ける。
pub fn parameter_sets(codec: Codec, width: u32, height: u32, fps: u32, init_qp: u32) -> Vec<u8> {
    match codec {
        Codec::H264 => [sps(width, height, fps), pps(init_qp)].concat(),
        Codec::H265 => {
            let level = h265_level(width, height, fps);
            [
                h265_vps(level),
                h265_sps(width, height, fps, level),
                h265_pps(init_qp),
            ]
            .concat()
        }
    }
}

fn sps(width: u32, height: u32, fps: u32) -> Vec<u8> {
    let mb_width = width.div_ceil(16);
    let mb_height = height.div_ceil(16);
    // はみ出した分の切り取りは、2画素単位で書く
    let right = (mb_width * 16 - width) / 2;
    let bottom = (mb_height * 16 - height) / 2;

    // Mainか、どのデコーダーでも復号できるConstrained Baseline
    let (profile, constraints) = if CABAC { (77, 0) } else { (66, 0xe0) };

    let mut bits = Bits::default();
    bits.u(8, profile); // profile_idc
    bits.u(8, constraints); // constraint_set0_flagからreserved_zero_2bitsまで
    bits.u(8, level(mb_width, mb_height, fps)); // level_idc
    bits.ue(0); // seq_parameter_set_id
    bits.ue(12); // log2_max_frame_num_minus4
    bits.ue(0); // pic_order_cnt_type
    bits.ue(12); // log2_max_pic_order_cnt_lsb_minus4
    bits.ue(REFERENCES); // max_num_ref_frames
    bits.u(1, 0); // gaps_in_frame_num_value_allowed_flag
    bits.ue(mb_width - 1); // pic_width_in_mbs_minus1
    bits.ue(mb_height - 1); // pic_height_in_map_units_minus1
    bits.u(1, 1); // frame_mbs_only_flag
    bits.u(1, 1); // direct_8x8_inference_flag
    if right + bottom > 0 {
        bits.u(1, 1); // frame_cropping_flag
        for offset in [0, right, 0, bottom] {
            bits.ue(offset);
        }
    } else {
        bits.u(1, 0); // frame_cropping_flag
    }
    bits.u(1, 1); // vui_parameters_present_flag
    bits.u(2, 0); // aspect_ratio_info_present_flagとoverscan_info_present_flag
    bits.colour();
    bits.u(5, 0); // chroma_loc_info_present_flagからpic_struct_present_flagまで
    // 並べ替えがないと伝えないと、デコーダーが次のフレームを待って出力を遅らせることがある
    bits.u(1, 1); // bitstream_restriction_flag
    bits.u(1, 1); // motion_vectors_over_pic_boundaries_flag
    bits.ue(0); // max_bytes_per_pic_denom
    bits.ue(0); // max_bits_per_mb_denom
    bits.ue(15); // log2_max_mv_length_horizontal
    bits.ue(15); // log2_max_mv_length_vertical
    bits.ue(0); // max_num_reorder_frames
    bits.ue(REFERENCES); // max_dec_frame_buffering
    bits.nal(&[0x67])
}

fn pps(init_qp: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.ue(0); // pic_parameter_set_id
    bits.ue(0); // seq_parameter_set_id
    bits.u(1, CABAC.into()); // entropy_coding_mode_flag
    bits.u(1, 0); // bottom_field_pic_order_in_frame_present_flag
    bits.ue(0); // num_slice_groups_minus1
    bits.ue(0); // num_ref_idx_l0_default_active_minus1
    bits.ue(0); // num_ref_idx_l1_default_active_minus1
    bits.u(1, 0); // weighted_pred_flag
    bits.u(2, 0); // weighted_bipred_idc
    bits.se(init_qp as i32 - 26); // pic_init_qp_minus26
    bits.se(0); // pic_init_qs_minus26
    bits.se(0); // chroma_qp_index_offset
    bits.u(1, 1); // deblocking_filter_control_present_flag
    bits.u(1, 0); // constrained_intra_pred_flag
    bits.u(1, 0); // redundant_pic_cnt_present_flag
    bits.nal(&[0x68])
}

/// フレームの大きさと1秒あたりのMB数の両方が収まる、いちばん低いlevel_idc
fn level(mb_width: u32, mb_height: u32, fps: u32) -> u32 {
    let mbs = mb_width * mb_height;
    let level = LEVELS.into_iter().find(|&(_, max_rate, max_size)| {
        mbs * fps <= max_rate
            && mbs <= max_size
            // 幅と高さは、それぞれ√(8*max_size)まで
            && mb_width.max(mb_height).pow(2) <= 8 * max_size
    });
    level.map_or(62, |(level, ..)| level)
}

fn h265_vps(level: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.u(4, 0); // vps_video_parameter_set_id
    bits.u(2, 3); // vps_base_layer_internal_flagとvps_base_layer_available_flag
    bits.u(6, 0); // vps_max_layers_minus1
    bits.u(3, 0); // vps_max_sub_layers_minus1
    bits.u(1, 1); // vps_temporal_id_nesting_flag
    bits.u(16, 0xffff); // vps_reserved_0xffff_16bits
    bits.h265_profile(level);
    bits.h265_reordering();
    bits.u(6, 0); // vps_max_layer_id
    bits.ue(0); // vps_num_layer_sets_minus1
    bits.u(1, 0); // vps_timing_info_present_flag
    bits.u(1, 0); // vps_extension_flag
    bits.nal(&[0x40, 1])
}

fn h265_sps(width: u32, height: u32, fps: u32, level: u32) -> Vec<u8> {
    // 大きさは最小のCB(8画素)に揃え、はみ出した分の切り取りは2画素単位で書く
    let (coded_width, coded_height) = (width.next_multiple_of(8), height.next_multiple_of(8));
    let right = (coded_width - width) / 2;
    let bottom = (coded_height - height) / 2;

    let mut bits = Bits::default();
    bits.u(4, 0); // sps_video_parameter_set_id
    bits.u(3, 0); // sps_max_sub_layers_minus1
    bits.u(1, 1); // sps_temporal_id_nesting_flag
    bits.h265_profile(level);
    bits.ue(0); // sps_seq_parameter_set_id
    bits.ue(1); // chroma_format_idc: 4:2:0
    bits.ue(coded_width); // pic_width_in_luma_samples
    bits.ue(coded_height); // pic_height_in_luma_samples
    if right + bottom > 0 {
        bits.u(1, 1); // conformance_window_flag
        for offset in [0, right, 0, bottom] {
            bits.ue(offset);
        }
    } else {
        bits.u(1, 0); // conformance_window_flag
    }
    bits.ue(0); // bit_depth_luma_minus8
    bits.ue(0); // bit_depth_chroma_minus8
    bits.ue(12); // log2_max_pic_order_cnt_lsb_minus4
    bits.h265_reordering();
    bits.ue(0); // log2_min_luma_coding_block_size_minus3
    bits.ue(3); // log2_diff_max_min_luma_coding_block_size
    bits.ue(0); // log2_min_luma_transform_block_size_minus2
    bits.ue(2); // log2_diff_max_min_luma_transform_block_size
    bits.ue(4); // max_transform_hierarchy_depth_inter
    bits.ue(2); // max_transform_hierarchy_depth_intra
    bits.u(1, 0); // scaling_list_enabled_flag
    bits.u(1, 1); // amp_enabled_flag
    bits.u(1, 1); // sample_adaptive_offset_enabled_flag
    bits.u(1, 0); // pcm_enabled_flag
    // 直前のフレームだけを参照する組を2つ
    bits.ue(2); // num_short_term_ref_pic_sets
    for set in 0..2 {
        if set > 0 {
            bits.u(1, 0); // inter_ref_pic_set_prediction_flag
        }
        bits.ue(1); // num_negative_pics
        bits.ue(0); // num_positive_pics
        bits.ue(0); // delta_poc_s0_minus1
        bits.u(1, 1); // used_by_curr_pic_s0_flag
    }
    bits.u(1, 0); // long_term_ref_pics_present_flag
    bits.u(1, 0); // sps_temporal_mvp_enabled_flag
    bits.u(1, 0); // strong_intra_smoothing_enabled_flag
    bits.u(1, 1); // vui_parameters_present_flag
    bits.u(2, 0); // aspect_ratio_info_present_flagとoverscan_info_present_flag
    bits.colour();
    bits.u(5, 0); // chroma_loc_info_present_flagからdefault_display_window_flagまで
    bits.u(1, 1); // vui_timing_info_present_flag
    bits.u(32, 1); // vui_num_units_in_tick
    bits.u(32, fps); // vui_time_scale
    bits.u(1, 0); // vui_poc_proportional_to_timing_flag
    bits.u(1, 0); // vui_hrd_parameters_present_flag
    bits.u(1, 1); // bitstream_restriction_flag
    bits.u(1, 1); // tiles_fixed_structure_flag
    bits.u(1, 1); // motion_vectors_over_pic_boundaries_flag
    bits.u(1, 1); // restricted_ref_pic_lists_flag
    bits.ue(0); // min_spatial_segmentation_idc
    bits.ue(0); // max_bytes_per_pic_denom
    bits.ue(0); // max_bits_per_min_cu_denom
    bits.ue(10); // log2_max_mv_length_horizontal
    bits.ue(8); // log2_max_mv_length_vertical
    bits.u(1, 0); // sps_extension_present_flag
    bits.nal(&[0x42, 1])
}

fn h265_pps(init_qp: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.ue(0); // pps_pic_parameter_set_id
    bits.ue(0); // pps_seq_parameter_set_id
    bits.u(1, 0); // dependent_slice_segments_enabled_flag
    bits.u(1, 0); // output_flag_present_flag
    bits.u(3, 0); // num_extra_slice_header_bits
    bits.u(1, 0); // sign_data_hiding_enabled_flag
    bits.u(1, 1); // cabac_init_present_flag
    bits.ue(0); // num_ref_idx_l0_default_active_minus1
    bits.ue(0); // num_ref_idx_l1_default_active_minus1
    bits.se(init_qp as i32 - 26); // init_qp_minus26
    bits.u(1, 0); // constrained_intra_pred_flag
    bits.u(1, 0); // transform_skip_enabled_flag
    bits.u(1, 0); // cu_qp_delta_enabled_flag
    bits.se(0); // pps_cb_qp_offset
    bits.se(0); // pps_cr_qp_offset
    bits.u(1, 0); // pps_slice_chroma_qp_offsets_present_flag
    bits.u(2, 0); // weighted_pred_flagとweighted_bipred_flag
    bits.u(1, 0); // transquant_bypass_enabled_flag
    bits.u(1, 0); // tiles_enabled_flag
    bits.u(1, 0); // entropy_coding_sync_enabled_flag
    bits.u(1, 1); // pps_loop_filter_across_slices_enabled_flag
    bits.u(1, 1); // deblocking_filter_control_present_flag
    bits.u(1, 0); // deblocking_filter_override_enabled_flag
    bits.u(1, 0); // pps_deblocking_filter_disabled_flag
    bits.se(0); // pps_beta_offset_div2
    bits.se(0); // pps_tc_offset_div2
    bits.u(1, 0); // pps_scaling_list_data_present_flag
    bits.u(1, 0); // lists_modification_present_flag
    bits.ue(0); // log2_parallel_merge_level_minus2
    bits.u(1, 0); // slice_segment_header_extension_present_flag
    bits.u(1, 0); // pps_extension_present_flag
    bits.nal(&[0x44, 1])
}

/// H.265の表A.8から、1フレームの画素数と1秒あたりの画素数が収まる、いちばん低いgeneral_level_idc
fn h265_level(width: u32, height: u32, fps: u32) -> u32 {
    let samples = width * height;
    let rate = u64::from(samples) * u64::from(fps);
    let level = H265_LEVELS
        .into_iter()
        .find(|&(_, max_rate, max_samples)| rate <= max_rate && samples <= max_samples);
    level.map_or(186, |(level, ..)| level)
}

/// 上の桁から並べたビット列
#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn u(&mut self, count: u32, value: u32) {
        self.0
            .extend((0..count).rev().map(|bit| value >> bit & 1 == 1));
    }

    fn ue(&mut self, value: u32) {
        let length = (value + 1).ilog2();
        self.u(length, 0);
        self.u(length + 1, value + 1);
    }

    fn se(&mut self, value: i32) {
        self.ue(if value > 0 {
            2 * value as u32 - 1
        } else {
            2 * value.unsigned_abs()
        });
    }

    /// VUIのvideo_signal_type。LT6911は、狭い範囲(16から235)のBT.709で渡す。
    fn colour(&mut self) {
        self.u(1, 1); // video_signal_type_present_flag
        self.u(3, 5); // video_format: 指定なし
        self.u(1, 0); // video_full_range_flag
        self.u(1, 1); // colour_description_present_flag
        self.u(8, 1); // colour_primaries
        self.u(8, 1); // transfer_characteristics
        self.u(8, 1); // matrix_coefficients
    }

    /// H.265のprofile_tier_level。MainプロファイルのMainティア。
    fn h265_profile(&mut self, level: u32) {
        self.u(8, 1); // general_profile_space、general_tier_flag、general_profile_idc
        self.u(32, 1 << 30); // general_profile_compatibility_flag[1]
        self.u(1, 1); // general_progressive_source_flag
        self.u(31, 0); // general_interlaced_source_flagからの47ビット
        self.u(16, 0);
        self.u(8, level); // general_level_idc
    }

    /// VPSとSPSに共通の、並べ替えがないことの宣言
    fn h265_reordering(&mut self) {
        self.u(1, 1); // sub_layer_ordering_info_present_flag
        self.ue(1); // max_dec_pic_buffering_minus1
        self.ue(0); // max_num_reorder_pics
        self.ue(0); // max_latency_increase_plus1
    }

    /// 終わりの印を付けて、開始コードから始まるNALにする
    fn nal(mut self, header: &[u8]) -> Vec<u8> {
        self.0.push(true);
        let mut nal = [&[0, 0, 0, 1], header].concat();
        let mut zeros = 0;
        for bits in self.0.chunks(8) {
            let byte = bits.iter().fold(0, |byte, &bit| byte << 1 | u8::from(bit));
            let byte = byte << (8 - bits.len());
            // 中身が開始コードに見えないように、3を挟む
            if zeros == 2 && byte <= 3 {
                nal.push(3);
                zeros = 0;
            }
            nal.push(byte);
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
        nal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NALの中身を先頭から読む
    struct Reader(std::vec::IntoIter<bool>);

    impl Reader {
        /// 開始コードとヘッダーを確かめ、間に挟まれた3を取り除く
        fn new(nal: &[u8], header: u8) -> Self {
            let mut bytes = nal.strip_prefix(&[0, 0, 0, 1, header]).unwrap().to_vec();
            while let Some(at) = bytes.windows(3).position(|bytes| bytes == [0, 0, 3]) {
                bytes.remove(at + 2);
            }
            let bits = |byte: u8| (0..8).rev().map(move |bit| byte >> bit & 1 == 1);
            let bits: Vec<_> = bytes.into_iter().flat_map(bits).collect();
            Self(bits.into_iter())
        }

        fn u(&mut self, count: usize) -> u32 {
            (0..count).fold(0, |value, _| value << 1 | u32::from(self.0.next().unwrap()))
        }

        fn ue(&mut self) -> u32 {
            let zeros = self.0.by_ref().take_while(|bit| !bit).count();
            (1 << zeros | self.u(zeros)) - 1
        }

        fn se(&mut self) -> i32 {
            let value = self.ue() as i32;
            if value % 2 == 1 {
                value / 2 + 1
            } else {
                -value / 2
            }
        }

        fn expect_end(mut self) {
            assert!(self.0.len() <= 8 && self.0.next() == Some(true));
            assert!(self.0.all(|bit| !bit));
        }
    }

    /// 設定と、回路が書くスライスの形式に合っていることを確かめる
    fn check(width: u32, height: u32, fps: u32, level: u32, init_qp: u32) {
        let stream = parameter_sets(Codec::H264, width, height, fps, init_qp);
        let pps = (5..).find(|&at| stream[at..].starts_with(&[0, 0, 0, 1]));
        let (sps, pps) = stream.split_at(pps.unwrap());

        let mut sps = Reader::new(sps, 0x67);
        let (profile, constraints) = if CABAC { (77, 0) } else { (66, 0xe0) };
        assert_eq!(
            [sps.u(8), sps.u(8), sps.u(8)],
            [profile, constraints, level],
            "{width}x{height}@{fps}"
        );
        // seq_parameter_set_id。続いてframe_numとpic_order_cnt_lsbが16ビット
        assert_eq!([sps.ue(), sps.ue(), sps.ue(), sps.ue()], [0, 12, 0, 12]);
        let references = sps.ue();
        assert_eq!((references, sps.u(1)), (2, 0));
        let (mb_width, mb_height) = (sps.ue() + 1, sps.ue() + 1);
        assert_eq!([sps.u(1), sps.u(1)], [1, 1]);
        let crop = if sps.u(1) == 1 {
            [sps.ue(), sps.ue(), sps.ue(), sps.ue()]
        } else {
            [0; 4]
        };
        assert_eq!(mb_width * 16 - 2 * (crop[0] + crop[1]), width);
        assert_eq!(mb_height * 16 - 2 * (crop[2] + crop[3]), height);
        // VUIにあるのは、色の決まりとbitstream_restrictionだけ
        assert_eq!([sps.u(1), sps.u(2)], [1, 0]);
        assert_eq!([sps.u(1), sps.u(3), sps.u(1), sps.u(1)], [1, 5, 0, 1]);
        assert_eq!([sps.u(8), sps.u(8), sps.u(8)], [1, 1, 1]);
        assert_eq!([sps.u(5), sps.u(1)], [0, 1]);
        assert_eq!(
            [sps.u(1), sps.ue(), sps.ue(), sps.ue(), sps.ue()],
            [1, 0, 0, 15, 15]
        );
        // max_num_reorder_framesとmax_dec_frame_buffering
        assert_eq!([sps.ue(), sps.ue()], [0, references]);
        sps.expect_end();

        let mut pps = Reader::new(pps, 0x68);
        assert_eq!([pps.ue(), pps.ue()], [0, 0]);
        assert_eq!([pps.u(1), pps.u(1)], [CABAC.into(), 0]);
        assert_eq!([pps.ue(), pps.ue(), pps.ue(), pps.u(3)], [0, 0, 0, 0]);
        assert_eq!([pps.se(), pps.se(), pps.se()], [init_qp as i32 - 26, 0, 0]);
        // スライスヘッダーに、デブロッキングの項目がある
        assert_eq!([pps.u(1), pps.u(1), pps.u(1)], [1, 0, 0]);
        pps.expect_end();
    }

    #[test]
    fn parameter_sets_describe_the_stream() {
        check(640, 480, 30, 30, 26);
        check(1280, 720, 30, 31, 27);
        check(1280, 720, 60, 32, 16);
        check(1366, 768, 60, 42, 51);
        check(1920, 1080, 30, 40, 32);
        check(1920, 1080, 60, 42, 37);
        check(2560, 1440, 30, 50, 32);
        check(2560, 1440, 60, 51, 32);
        check(3840, 2160, 30, 51, 32);
        check(3840, 2160, 60, 52, 32);
        check(4096, 2400, 60, 60, 32);
        // 小さくても細長ければ、幅の上限で決まる
        check(4096, 64, 30, 40, 32);
    }

    /// 色の決まりのほかは純正と同じだと確かめられた、参照元の出力と比べる
    #[test]
    fn matches_the_reference_for_h265() {
        let reference = include_str!("../tests/onekvm.txt");
        let mut compared = 0;
        for line in reference.lines().filter(|line| line.starts_with("h265 ")) {
            let mut cells = line.split(' ').skip(1);
            let mut field = || cells.next().unwrap().parse().unwrap();
            let stream = parameter_sets(Codec::H265, field(), field(), field(), field());
            let stream: String = stream.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(stream, cells.next().unwrap(), "{line}");
            compared += 1;
        }
        assert_eq!(compared, 12);
    }

    #[test]
    fn nal_never_contains_a_start_code() {
        let mut bits = Bits::default();
        for byte in [0, 0, 0, 0, 3, 0, 0, 4] {
            bits.u(8, byte);
        }
        let expected = [0, 0, 3, 0, 0, 3, 3, 0, 0, 4, 0x80];
        assert_eq!(bits.nal(&[0x67])[5..], expected);
    }
}
