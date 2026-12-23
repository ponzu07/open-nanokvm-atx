//! 回路はスライスしか書かないので、SPSとPPSはここで作る。
//! 値は、回路が書くスライスヘッダーの形式に合わせてある。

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

/// IDRの前に付けるSPSとPPS
pub fn parameter_sets(width: u32, height: u32, fps: u32, init_qp: u32) -> Vec<u8> {
    let mut stream = sps(width, height, fps);
    stream.extend(pps(init_qp));
    stream
}

fn sps(width: u32, height: u32, fps: u32) -> Vec<u8> {
    let mb_width = width.div_ceil(16);
    let mb_height = height.div_ceil(16);
    // はみ出した分の切り取りは、2画素単位で書く
    let right = (mb_width * 16 - width) / 2;
    let bottom = (mb_height * 16 - height) / 2;

    let mut bits = Bits::default();
    bits.u(8, 77); // profile_idc: Main
    bits.u(8, 0); // constraint_set0_flagからreserved_zero_2bitsまで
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
    bits.u(8, 0); // aspect_ratio_info_present_flagからpic_struct_present_flagまで
    // 並べ替えがないと伝えないと、デコーダーが次のフレームを待って出力を遅らせることがある
    bits.u(1, 1); // bitstream_restriction_flag
    bits.u(1, 1); // motion_vectors_over_pic_boundaries_flag
    bits.ue(0); // max_bytes_per_pic_denom
    bits.ue(0); // max_bits_per_mb_denom
    bits.ue(15); // log2_max_mv_length_horizontal
    bits.ue(15); // log2_max_mv_length_vertical
    bits.ue(0); // max_num_reorder_frames
    bits.ue(REFERENCES); // max_dec_frame_buffering
    bits.nal(0x67)
}

fn pps(init_qp: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.ue(0); // pic_parameter_set_id
    bits.ue(0); // seq_parameter_set_id
    bits.u(1, 1); // entropy_coding_mode_flag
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
    bits.nal(0x68)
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

    /// 終わりの印を付けて、開始コードから始まるNALにする
    fn nal(mut self, header: u8) -> Vec<u8> {
        self.0.push(true);
        let mut nal = vec![0, 0, 0, 1, header];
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
        let stream = parameter_sets(width, height, fps, init_qp);
        let pps = (5..).find(|&at| stream[at..].starts_with(&[0, 0, 0, 1]));
        let (sps, pps) = stream.split_at(pps.unwrap());

        let mut sps = Reader::new(sps, 0x67);
        assert_eq!(
            [sps.u(8), sps.u(8), sps.u(8)],
            [77, 0, level],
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
        // VUIにあるのはbitstream_restrictionだけ
        assert_eq!([sps.u(1), sps.u(8), sps.u(1)], [1, 0, 1]);
        assert_eq!(
            [sps.u(1), sps.ue(), sps.ue(), sps.ue(), sps.ue()],
            [1, 0, 0, 15, 15]
        );
        // max_num_reorder_framesとmax_dec_frame_buffering
        assert_eq!([sps.ue(), sps.ue()], [0, references]);
        sps.expect_end();

        let mut pps = Reader::new(pps, 0x68);
        assert_eq!([pps.ue(), pps.ue()], [0, 0]);
        // CABACを使う
        assert_eq!([pps.u(1), pps.u(1)], [1, 0]);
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

    #[test]
    fn nal_never_contains_a_start_code() {
        let mut bits = Bits::default();
        for byte in [0, 0, 0, 0, 3, 0, 0, 4] {
            bits.u(8, byte);
        }
        let expected = [0, 0, 3, 0, 0, 3, 3, 0, 0, 4, 0x80];
        assert_eq!(bits.nal(0x67)[5..], expected);
    }
}
