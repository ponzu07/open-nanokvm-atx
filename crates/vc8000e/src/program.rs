//! 1フレームを固定のQPで符号化するレジスターの設定と、それを回路に書き込む命令列。
//! 設定は純正エンコーダーの動きから求められたもので、意味の分からない値も多い。

use crate::{
    CABAC, Codec,
    tables::{COMMON, COMMON_H265, COST_I, COST_P, COST_P_H265, LAMBDA},
};

/// 作業メモリーの先頭から、スライスが書かれる位置までのバイト数
pub const SLICE: u32 = 0x28;

/// 符号化する1フレーム
pub struct Frame {
    /// IDRならtrue、Pならfalse
    pub key: bool,
    /// IDRから数えた番号。スライスヘッダーでは16ビットなので、65536枚で0に戻る
    pub number: u16,
    /// 16から51まで
    pub qp: u32,
    /// PPSに書いたQP。qpとの差は、回路がスライスヘッダーに書く
    pub init_qp: u32,
}

/// 作業メモリーの配置。位置は先頭からのバイト数で表す。
///
/// 用途の分からない領域は、アドレスを書くレジスターの番号で呼ぶ。2つある領域はフレームごとに
/// 入れ替え、片方に書きながら、もう片方にある前のフレームを参照する。
pub struct Layout {
    codec: Codec,
    cabac: bool,
    width: u32,
    height: u32,
    /// 入力の1行のバイト数
    stride: u32,
    /// マクロブロック(MB、16x16画素)で数えた大きさ
    mb_width: u32,
    mb_height: u32,
    /// 参照画像のMBの数。縦横とも4MB単位に切り上げる
    ref_mbs: u32,
    /// スライスの大きさの上限
    pub slice_limit: u32,
    s10: u32,
    luma: [u32; 2],
    chroma: [u32; 2],
    s46: u32,
    s72: [u32; 2],
    s60: [u32; 2],
    s114: [u32; 2],
    s27: u32,
    /// 作業メモリー全体の大きさ
    pub size: u32,
}

impl Layout {
    pub fn new(codec: Codec, width: u32, height: u32, stride: u32) -> Self {
        let mb_width = width.div_ceil(16);
        let mb_height = height.div_ceil(16);
        let ref_mbs = mb_width.next_multiple_of(4) * mb_height.next_multiple_of(4);
        let slice_limit = 2 * width * height + 0xffd8;

        let mut size = 0;
        let mut place = |bytes: u32| {
            let offset = size;
            size += bytes.next_multiple_of(4096);
            offset
        };
        place(slice_limit + 0x1000);
        let s10 = place(width * height / 8);
        let luma = [place(ref_mbs * 272), place(ref_mbs * 272)];
        let chroma = [place(ref_mbs * 128), place(ref_mbs * 128)];
        let s46 = place(0x12000);
        let s72 = [place(ref_mbs * 272), place(ref_mbs * 272)];
        let s60 = [place(ref_mbs * 4), place(ref_mbs * 4)];
        // 回路のレート制御が使う場所。今は使わないが、実機で動いた配置から変えない
        place(ref_mbs);
        place(ref_mbs);
        let s114 = [place(ref_mbs / 2), place(ref_mbs / 2)];
        let s27 = place(0x10000);
        place(0x4000);

        Self {
            codec,
            cabac: CABAC,
            width,
            height,
            stride,
            mb_width,
            mb_height,
            ref_mbs,
            slice_limit,
            s10,
            luma,
            chroma,
            s46,
            s72,
            s60,
            s114,
            s27,
            size,
        }
    }

    /// 出力の領域の大きさ。先頭にあり、次の領域の手前まで続く。
    pub fn output_size(&self) -> u32 {
        self.s10
    }

    /// 入力の1フレームの大きさ
    pub fn input_size(&self) -> u32 {
        self.stride * self.height
    }

    /// レジスターの設定。添字がレジスターの番号で、0は使わない。
    fn registers(&self, memory: u32, input: u32, frame: &Frame) -> [u32; 512] {
        let idr = frame.key;
        let now = usize::from(frame.number % 2);
        let before = 1 - now;
        // 端のMBのうち、画像からはみ出す画素数
        let right = self.mb_width * 16 - self.width;
        let bottom = self.mb_height * 16 - self.height;
        let pitch = self.mb_width.next_multiple_of(4) * 4;
        let s62 = (self.ref_mbs / 2).next_multiple_of(64);

        let mut r = [0; 512];
        for (number, value) in COMMON {
            r[number] = value;
        }

        r[5] = (self.mb_width * 8) << 20 | (self.mb_height * 16 + 3) << 8 | if idr { 2 } else { 0 };
        r[38] = 0x2000_0000 | self.width << 6 | (right % 8) << 3 | (bottom % 8) << 1;
        r[134] = 0x0a00_0000 | (0x10_0000 / self.ref_mbs);
        r[193] = if idr { 0x0010_010c } else { 0x0020_0108 }
            | u32::from(right >= 8) << 6
            | u32::from(bottom >= 8) << 4
            | u32::from(self.cabac);
        r[210] = self.stride << 11 | 0xff8;
        r[212] = pitch << 16 | 0xff8;
        r[213] = pitch << 16 | 0x3fe0;
        r[237] = pitch << 16 | 0x44;
        r[261] = (self.mb_width * 16) << 16 | 0x400;

        r[7] = frame.init_qp << 26 | frame.qp << 8;
        // コストと重みは、QP35より上では変わらない
        let qp = frame.qp.min(35) as usize - 16;
        let (lambda, costs) = match (self.codec, idr) {
            (_, true) => (LAMBDA[qp + 3], &COST_I),
            (Codec::H264, false) => (LAMBDA[qp], &COST_P),
            // QP34の重みだけ、コストの表と同じ所が違う
            (Codec::H265, false) if qp == 34 - 16 => (0x0180_0810, &COST_P_H265),
            (Codec::H265, false) => (LAMBDA[qp + 3], &COST_P_H265),
        };
        r[37] = lambda;
        for i in 0..8 {
            r[125 + i] = costs[qp + 14 - 2 * i];
        }

        // スライスヘッダーのframe_numとpic_order_cnt_lsb
        r[11] = frame.number.into();
        r[192] = frame.number.into();

        r[8] = memory + SLICE;
        r[9] = self.slice_limit;
        r[10] = memory + self.s10 + 8;
        r[12] = input;
        // YUYVでは使われないが、純正と同じく入力の続きを指しておく
        r[13] = input.wrapping_add(self.input_size());
        r[14] = input.wrapping_add(self.input_size() / 2 * 3);
        r[15] = memory + self.luma[now];
        r[16] = memory + self.chroma[now];
        r[27] = memory + self.s27 + 0x300;
        r[46] = memory + self.s46;
        r[60] = memory + self.s60[now];
        r[62] = memory + self.s60[now] + s62;
        r[72] = memory + self.s72[now];
        r[114] = memory + self.s114[now];

        if !idr {
            r[17] = 0xffd0_007c;
            r[18] = memory + self.luma[before];
            r[19] = memory + self.chroma[before];
            r[64] = memory + self.s60[before];
            r[66] = memory + self.s60[before] + s62;
            r[74] = memory + self.s72[before];
            r[170] = 0x0019_9a00;
            r[171] = 0x0028_7a00;
            r[191] = 0x0400_0000;
            r[197] = 0xffc0_0000;
            r[198] = 0x0000_0e00;
        }
        if self.codec == Codec::H265 {
            self.h265(&mut r, idr);
        }
        r
    }

    /// H.264の設定を、H.265のものに直す。作業メモリーの配置とコストの決まりは同じ。
    fn h265(&self, r: &mut [u32; 512], idr: bool) {
        for (number, value) in COMMON_H265 {
            r[number] = value;
        }
        // 大きさは、MBではなく最小のCB(8画素)に揃える
        let width = self.width.next_multiple_of(8);
        let height = self.height.next_multiple_of(8);
        r[5] = (width / 2) << 20 | height << 8 | if idr { 2 } else { 0 };
        r[261] = width << 16 | 0x400;
        r[114] = 0;
        if !idr {
            r[6] = 0x0020_0002;
            r[170] = 0x0033_3300;
            r[171] = 0x0039_3e00;
            r[191] = 0x0400_0000;
            // pic_order_cnt_lsbは11番から作られる
            r[192] = 0;
            r[198] = 0;
        }
    }

    /// 1フレームを符号化する命令列
    pub fn commands(&self, memory: u32, input: u32, status: u64, frame: &Frame) -> Vec<u32> {
        commands(&self.registers(memory, input, frame), &[], status)
    }
}

/// レジスターを設定して回路を動かし、終わったときの値を`status`に書き出す命令列。
/// `before`は、動かす前に続けて書く番地と値。
/// ドライバーは、先頭と末尾から決まった位置に、続きの命令列のアドレスなどを書き込む。
pub fn commands(registers: &[u32; 512], before: &[(u32, u32)], status: u64) -> Vec<u32> {
    let write = |count: u32, address: u32| 0x0800_0000 | count << 16 | address;
    let read = |count: u32, address: u32| 0xb000_0000 | count << 16 | address;
    let clear = |address: u32| 0xd000_0000 | address;
    // エンコーダーのレジスターは0x1000番地から並ぶ
    let register = |number: u32| 0x1000 + 4 * number;

    let mut words = vec![read(1, 0x68), 0, 0, 0];
    words.push(write(511, register(1)));
    words.extend(&registers[1..]);
    for &(address, value) in before {
        words.extend([write(1, address), value]);
    }
    words.extend([write(1, 0x2800), 0x44]);
    for i in 0..16 {
        words.extend([write(1, 0x2014 + 0x20 * i), 0]);
    }
    // 最後のビットを立てると符号化が始まる
    words.extend([write(1, register(5)), registers[5] | 1]);
    // 終わるのを待つ
    words.extend([0x4800_0001, 0]);
    words.extend([
        read(512, register(0)),
        status as u32,
        (status >> 32) as u32,
        0,
    ]);
    words.extend([clear(register(5)), !1, clear(register(1)), !0]);
    words.extend([read(27, 0), 0, 0, 0]);
    words.extend([0xca00_0000, 0, 0, 0]);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1行目は出所、2行目はどのフレームでも同じ値。3行目からは1行が1フレームで、
    /// 種類、幅、高さ、番号、QP、PPSのQP、「レジスター:値」と並ぶ。
    /// 続けて符号化したIDRとPが、2行ずつ組になっている。
    ///
    /// 種類は、fixedがQPを固定したもの、cbrがレート制御も回路に任せたもの、
    /// baselineがcbrのうちCABACを使わないもの。
    const VENDOR: [(Codec, &str); 2] = [
        (Codec::H264, include_str!("../tests/vendor.txt")),
        (Codec::H265, include_str!("../tests/vendor_h265.txt")),
    ];

    /// アドレスと出力の上限は、純正と違ってよい
    const ADDRESSES: [usize; 21] = [
        8, 9, 10, 12, 13, 14, 15, 16, 18, 19, 27, 46, 60, 62, 64, 66, 72, 74, 114, 239, 241,
    ];
    /// レート制御も回路に任せるときだけ使うもの
    const RATE_CONTROL: [usize; 12] = [6, 22, 105, 106, 107, 172, 173, 243, 244, 245, 246, 247];

    fn parse<'a>(cells: impl Iterator<Item = &'a str>, registers: &mut [u32; 512]) {
        for cell in cells {
            let (number, value) = cell.split_once(':').unwrap();
            registers[number.parse::<usize>().unwrap()] = u32::from_str_radix(value, 16).unwrap();
        }
    }

    /// 命令列を実行したあとの、エンコーダーのレジスターの値
    fn execute(commands: &[u32]) -> [u32; 512] {
        let mut space = [0; 0x1000];
        let mut rest = commands;
        while let [word, tail @ ..] = rest {
            let count = (word >> 16 & 0x3ff) as usize;
            let first = (word & 0xffff) as usize / 4;
            let size = match word >> 27 {
                0x01 => {
                    space[first..first + count].copy_from_slice(&tail[..count]);
                    (1 + count).next_multiple_of(2)
                }
                0x09 | 0x1a => 2, // 待つ、割り込みを消す
                0x16 | 0x19 => 4, // 読み出す、次の命令列へ移る
                _ => panic!("知らない命令: {word:#x}"),
            };
            rest = &rest[size..];
        }
        *space[0x400..].first_chunk().unwrap()
    }

    #[test]
    fn matches_the_vendor_encoder() {
        for (codec, vendor) in VENDOR {
            compare(codec, vendor);
        }
    }

    fn compare(codec: Codec, vendor: &str) {
        let mut lines = vendor.lines().skip(1);
        let mut common = [0; 512];
        parse(lines.next().unwrap().split(' '), &mut common);
        let mut idr = (common, common);
        for line in lines {
            let mut cells = line.split(' ');
            let kind = cells.next().unwrap();
            let mut field = || cells.next().unwrap().parse().unwrap();
            let (width, height) = (field(), field());
            let mut layout = Layout::new(codec, width, height, 2 * width);
            layout.cabac = kind != "baseline";
            let number = field() as u16;
            let frame = Frame {
                key: number == 0,
                number,
                qp: field(),
                init_qp: field(),
            };
            let mut vendor = common;
            parse(cells, &mut vendor);
            let ours = execute(&layout.commands(0x7000_0000, 0x4000_0000, 0, &frame));
            let name = &line[..30];

            for register in 1..512 {
                let differs = ADDRESSES.contains(&register)
                    || kind != "fixed" && RATE_CONTROL.contains(&register)
                    // 純正は、Pフレームではここに前のフレームの結果を残している
                    || !frame.key && register == 105;
                if !differs {
                    let (ours, vendor) = (ours[register], vendor[register]);
                    assert_eq!(ours, vendor, "{name}: レジスター{register}");
                }
            }

            assert_eq!(ours[62] - ours[60], vendor[62] - vendor[60], "{name}");
            if frame.key {
                idr = (ours, vendor);
                continue;
            }
            // 2つの領域の間隔と、PがIDRの書いた領域を参照すること
            let pairs = [(15, 15), (16, 16), (72, 72), (114, 114)];
            let references = [(18, 15), (19, 16), (64, 60), (66, 62), (74, 72)];
            for (p, i) in pairs.into_iter().chain(references) {
                let ours = ours[p].wrapping_sub(idr.0[i]);
                let vendor = vendor[p].wrapping_sub(idr.1[i]);
                assert_eq!(ours, vendor, "{name}: レジスター{p}と{i}");
            }
        }
    }

    /// ドライバーは、先頭の3語、末尾の7語と4語に、実行する直前に書き込む
    #[test]
    fn keeps_the_words_the_driver_fills_in() {
        let frame = Frame {
            key: true,
            number: 0,
            qp: 32,
            init_qp: 32,
        };
        let layout = Layout::new(Codec::H264, 1920, 1080, 3840);
        let commands = layout.commands(0, 0, 0x1_2345_6800, &frame);
        assert_eq!(commands.len(), 570);
        assert_eq!(commands[..4], [0xb001_0068, 0, 0, 0]);
        assert_eq!(commands[554..558], [0xb200_1000, 0x2345_6800, 1, 0]);
        let end = [0xb01b_0000, 0, 0, 0, 0xca00_0000, 0, 0, 0];
        assert_eq!(commands[562..], end);
    }
}
