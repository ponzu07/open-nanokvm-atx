//! JPEGの回路(JENC)に書く設定と、JPEGのヘッダー。回路はヘッダーの続きだけを書く。
//!
//! 設定の値はonekvm-video-ax630c(<https://github.com/onekvm/onekvm-video-ax630c>)の
//! src/ax_mjpeg.h(MIT)による。

use crate::{
    FINISHED, FINISHED_OR_FAILED, Input,
    device::{Core, Device},
    failed, invalid, program,
    tables::HUFFMAN,
    unsupported,
};
use std::{io, os::fd::BorrowedFd};

/// JPEG規格の表K.1とK.2。輝度と色差の量子化の幅
const QUANTIZATION: [[u8; 64]; 2] = [
    [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69,
        56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81,
        104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ],
    [
        17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99,
        99, 47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    ],
];

/// この画質からは、ヘッダーの幅ではなくICCプロファイルで明るさを広げる
const WITH_PROFILE: u32 = 95;

/// 回路の状態。出力の領域に入りきらなかった
const FULL: u32 = 0x020;

/// 開いているJPEGのエンコーダー
pub struct Encoder {
    device: Device,
    jpeg: Jpeg,
    quality: u32,
    /// 入力の1行のバイト数
    stride: u32,
    /// 出力の領域の大きさ
    capacity: u32,
    /// 始めた画像の入力
    started: Option<Input>,
}

impl Encoder {
    /// `stride`は、入力の1行のバイト数。
    pub fn open(width: u32, height: u32, stride: u32) -> io::Result<Self> {
        if unsupported(width, height, stride) {
            return Err(invalid(format!(
                "unsupported size: {width}x{height}, {stride} bytes per line"
            )));
        }
        // 圧縮前(YUYV)の大きさがあれば、最高の画質でもたいてい入る
        let capacity = (2 * width * height).next_multiple_of(4096);
        let quality = 80;
        Ok(Self {
            device: Device::open(Core::Jpeg, capacity, capacity)?,
            jpeg: Jpeg::new(width, height, quality),
            quality,
            stride,
            capacity,
            started: None,
        })
    }

    /// 使い方は`Encoder::import`と同じ。
    pub fn import(&self, dmabuf: BorrowedFd<'_>) -> io::Result<Input> {
        self.device.import(dmabuf, self.stride * self.jpeg.height)
    }

    /// 1枚の圧縮を始める。`quality`は1から100まで。
    /// `finish`が返るまで、入力の画像を変えてはいけない。
    pub fn start(&mut self, input: &Input, quality: u32) -> io::Result<()> {
        if self.quality != quality {
            self.quality = quality;
            self.jpeg = Jpeg::new(self.jpeg.width, self.jpeg.height, quality);
        }
        self.device.start(input, |memory, input, status| {
            self.jpeg
                .commands(input, self.stride, memory, self.capacity, status)
        })?;
        self.started = Some(input.clone());
        Ok(())
    }

    /// `start`で始めた1枚を、`out`の末尾に足す。入りきらなければ、画質を下げて作り直す。
    /// 失敗したときは`out`を変えないが、開き直しが要る。
    pub fn finish(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        loop {
            let (status, size) = self.device.finish()?;
            let input = self.started.take();
            if status & FINISHED_OR_FAILED == FINISHED && size > 0 && size < self.capacity {
                let header = &self.jpeg.header;
                out.extend_from_slice(header);
                out.extend_from_slice(self.device.output(header.len(), size as usize));
                return Ok(());
            }
            let Some(input) = input.filter(|_| status & FULL != 0 && self.quality > 1) else {
                return Err(failed(status, size));
            };
            self.start(&input, self.quality / 2)?;
        }
    }
}

/// 大きさと画質の決まったJPEG
struct Jpeg {
    width: u32,
    height: u32,
    /// 回路に渡す量子化の幅
    quantization: [[u8; 64]; 2],
    header: Vec<u8>,
}

impl Jpeg {
    /// 映像の明るさは16から235までなので、JPEGの決まりの0から255までに広げて見せる。
    ///
    /// 復号する側は、係数にヘッダーの幅を掛ける。ヘッダーにだけ広い幅を書けば、CPUで変換しなくても
    /// 広がり、どのプログラムでも同じに見える。ただし幅は整数なので、6より細かくできず、42dBほどで
    /// 頭打ちになる。それより高い画質では、細かい幅をそのまま使い、ICCプロファイルで広げる。
    /// 色を直さないプログラムでは、この画質だけ白が灰色に見える。
    fn new(width: u32, height: u32, quality: u32) -> Self {
        let quantization = scaled(percent(quality));
        if quality >= WITH_PROFILE {
            return Self::with_tables(width, height, quantization, &quantization, &profile());
        }
        let pairs: [_; 2] = std::array::from_fn(|table| {
            quantization[table].map(|step| expanded(step, [219, 224][table]))
        });
        let shown = pairs.map(|table| table.map(|(_, shown)| shown));
        Self::with_tables(
            width,
            height,
            pairs.map(|table| table.map(|(step, _)| step)),
            &shown,
            &[],
        )
    }

    /// `shown`はヘッダーに書く幅、`marker`は先頭に挟む区画。
    fn with_tables(
        width: u32,
        height: u32,
        quantization: [[u8; 64]; 2],
        shown: &[[u8; 64]; 2],
        marker: &[u8],
    ) -> Self {
        let mut header = [&[0xff, 0xd8], marker].concat();
        for (number, table) in shown.iter().enumerate() {
            header.extend([0xff, 0xdb, 0, 67, number as u8]);
            header.extend(zigzag().map(|at| table[at]));
        }
        header.extend(HUFFMAN);
        let [_, _, h1, h0] = height.to_be_bytes();
        let [_, _, w1, w0] = width.to_be_bytes();
        // SOF0: 8ビット、3成分、4:2:0
        header.extend([0xff, 0xc0, 0, 17, 8, h1, h0, w1, w0, 3]);
        header.extend([1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        // SOS
        header.extend([0xff, 0xda, 0, 12, 3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]);
        Self {
            width,
            height,
            quantization,
            header,
        }
    }

    /// レジスターの設定。添字がレジスターの番号で、0は使わない。
    fn registers(&self, input: u32, stride: u32, output: u32, capacity: u32) -> [u32; 512] {
        let header = self.header.len() as u32;
        let mut r = [0; 512];
        r[1] = 0x0000_09fd;
        r[2] = 0x0000_00f0;
        r[3] = 0xff00_0000;
        r[4] = 0x8000_0000;
        r[5] = self.width.div_ceil(16) << 21 | self.height.div_ceil(16) << 9;
        r[8] = output + header;
        r[9] = capacity - header;
        r[12] = input;
        r[20] = stride << 16;
        r[38] = 0x2000_0000;
        r[39] = 0x4c85_962b;
        r[40] = 0x1d50_9090;
        r[41] = 0xb694_0000;
        r[81] = 0x1000_0000;
        // 縦に並ぶ4つの幅を1語にし、2列ずつ、上半分、下半分の順に書く
        for (table, words) in self.quantization.iter().zip(r[82..114].chunks_mut(16)) {
            for (i, word) in words.iter_mut().enumerate() {
                let first = i / 4 * 2 + i % 2 + i / 2 % 2 * 32;
                *word = u32::from_be_bytes([0, 8, 16, 24].map(|down| table[first + down]));
            }
        }
        // 映像の回路では「下の8行は画像からはみ出す」の印。参照元は、はみ出さない大きさでも立てる
        r[193] = 0x0000_0010;
        r[210] = stride << 11;
        r[246] = 0x0000_1000;
        r[261] = 0x0000_0400;
        r[272] = 0xffff_ffff;
        r[289] = 0x9090_b694;
        r[349] = 0x8000_0000;
        r
    }

    /// 1枚を圧縮する命令列。`stride`は入力の1行のバイト数、`capacity`は出力の大きさ。
    fn commands(
        &self,
        input: u32,
        stride: u32,
        output: u32,
        capacity: u32,
        status: u64,
    ) -> Vec<u32> {
        let clear = [0x10, 0, 0x10, 0].map(|value| (0x1184, value));
        program::commands(
            &self.registers(input, stride, output, capacity),
            &clear,
            status,
        )
    }
}

/// 規格の表に掛ける割合(%)。libjpegの決まりの8割で、画質80のときに純正の表(32%)と同じになる。
fn percent(quality: u32) -> u32 {
    let quality = quality.clamp(1, 100);
    let percent = if quality < 50 {
        5000 / quality
    } else {
        200 - 2 * quality
    };
    percent * 4 / 5
}

fn scaled(percent: u32) -> [[u8; 64]; 2] {
    QUANTIZATION
        .map(|table| table.map(|step| ((u32::from(step) * percent + 50) / 100).clamp(1, 255) as u8))
}

/// `range`段階を255段階に広げる比になる整数の幅の組のうち、`step`に近いもの。
/// 6より細かい幅では比を合わせられない。
fn expanded(step: u8, range: u32) -> (u8, u8) {
    let shown = |step: u32| (step * 255 + range / 2) / range;
    let error = |&step: &u32| (shown(step) * range).abs_diff(step * 255) * 1000 / step;
    let step = u32::from(step).clamp(8, 198);
    let best = (step - 2..=step + 2).min_by_key(error).unwrap_or(step);
    (best as u8, shown(best) as u8)
}

/// sRGBの、明るさが16から235までのものとして見せるICCプロファイル(APP2の区画)
fn profile() -> Vec<u8> {
    let fixed = |value: f64| ((value * 65536.0).round() as i32).to_be_bytes();
    let tag = |kind: &[u8; 4], values: &[f64]| {
        let values: Vec<u8> = values.iter().flat_map(|&value| fixed(value)).collect();
        [kind, &[0; 4], &values[..]].concat()
    };
    let text = |text: &str| {
        let text: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let words = [1, 12, u32::from_be_bytes(*b"enUS"), text.len() as u32, 28];
        let words = words.map(u32::to_be_bytes).concat();
        [&b"mluc\0\0\0\0"[..], &words, &text].concat()
    };
    // sRGBの曲線の式の入力を、(x * 255 - 16) / 219にしたもの。種類4の式で、続きに7つの係数が並ぶ
    let (scale, black) = (255.0 / 219.0, 16.0 / 219.0);
    let mut curve = tag(
        b"para",
        &[
            0.0,
            2.4,
            scale / 1.055,
            (0.055 - black) / 1.055,
            scale / 12.92,
            (0.04045 + black) / scale,
            0.0,
            -black / 12.92,
        ],
    );
    curve[9] = 4;
    let tags = [
        (b"desc", text("sRGB, 16-235")),
        (b"cprt", text("CC0")),
        (b"wtpt", tag(b"XYZ ", &[0.9642, 1.0, 0.8249])),
        (b"rXYZ", tag(b"XYZ ", &[0.436_07, 0.222_49, 0.013_92])),
        (b"gXYZ", tag(b"XYZ ", &[0.385_15, 0.716_87, 0.097_08])),
        (b"bXYZ", tag(b"XYZ ", &[0.143_07, 0.060_61, 0.714_10])),
        (b"rTRC", curve.clone()),
        (b"gTRC", curve.clone()),
        (b"bTRC", curve),
    ];

    let start = 128 + 4 + 12 * tags.len();
    let (mut table, mut data) = ((tags.len() as u32).to_be_bytes().to_vec(), Vec::new());
    for (name, tag) in tags {
        table.extend(name);
        table.extend(((start + data.len()) as u32).to_be_bytes());
        table.extend((tag.len() as u32).to_be_bytes());
        data.extend(tag);
        data.resize(data.len().next_multiple_of(4), 0);
    }

    let mut header = [0; 128];
    header[..4].copy_from_slice(&((start + data.len()) as u32).to_be_bytes());
    header[8..24].copy_from_slice(b"\x04\x30\0\0mntrRGB XYZ ");
    header[36..40].copy_from_slice(b"acsp");
    header[68..80].copy_from_slice(&[0.9642, 1.0, 0.8249].map(fixed).concat());

    let mut marker = [
        b"\xff\xe2\0\0ICC_PROFILE\0\x01\x01",
        &header[..],
        &table,
        &data,
    ]
    .concat();
    // 回路が書き始める位置の端数を、プロファイルのないときと同じにする
    marker.resize(marker.len().next_multiple_of(64), 0);
    let length = (marker.len() - 2) as u16;
    marker[2..4].copy_from_slice(&length.to_be_bytes());
    marker
}

/// 左上から斜めに進む順の、行ごとに数えた位置
fn zigzag() -> impl Iterator<Item = usize> {
    (0..15).flat_map(|sum: usize| {
        let along = sum.saturating_sub(7)..=sum.min(7);
        let mut cells: Vec<_> = along.map(|row| 8 * row + sum - row).collect();
        if sum.is_multiple_of(2) {
            cells.reverse();
        }
        cells
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFERENCE: &str = include_str!("../tests/onekvm.txt");

    /// 参照元と同じく、libjpegの画質の表をそのまま使う
    fn as_reference(width: u32, height: u32, quality: u32) -> Jpeg {
        let tables = scaled(match quality {
            ..50 => 5000 / quality,
            _ => 200 - 2 * quality,
        });
        Jpeg::with_tables(width, height, tables, &tables, &[])
    }

    #[test]
    fn matches_the_reference() {
        let mut compared = 0;
        for line in REFERENCE.lines() {
            let mut cells = line.split(' ');
            let kind = cells.next().unwrap();
            let mut field = || cells.next().unwrap().parse::<u32>().unwrap();
            match kind {
                "jpeg" => {
                    let jpeg = as_reference(field(), field(), field());
                    let header: String = jpeg.header.iter().map(|b| format!("{b:02x}")).collect();
                    assert_eq!(header, cells.next().unwrap());
                }
                "command" => {
                    let jpeg = as_reference(field(), field(), field());
                    let stride = field();
                    let mut expected = [0; 578];
                    for cell in cells.filter(|cell| !cell.is_empty()) {
                        let (at, value) = cell.split_once(':').unwrap();
                        expected[at.parse::<usize>().unwrap()] =
                            u32::from_str_radix(value, 16).unwrap();
                    }
                    let ours =
                        jpeg.commands(0x4800_0000, stride, 0x5000_0000, 0x80_0000, 0x1_4400_0800);
                    assert_eq!(ours, expected, "{}x{}", jpeg.width, jpeg.height);
                }
                _ => continue,
            }
            compared += 1;
        }
        assert_eq!(compared, 24);
    }

    /// 広げる比が、どの画質でも255/219と255/224に合うこと
    #[test]
    fn expands_every_step_by_the_same_ratio() {
        for quality in 1..WITH_PROFILE {
            let jpeg = Jpeg::new(64, 64, quality);
            for (table, range) in [219.0, 224.0].into_iter().enumerate() {
                let header = 2 + 69 * table + 5;
                for (i, at) in zigzag().enumerate() {
                    let step = f64::from(jpeg.quantization[table][at]);
                    let ratio = f64::from(jpeg.header[header + i]) / step / (255.0 / range);
                    assert!(
                        (ratio - 1.0).abs() < 0.02,
                        "{quality} {table} {at}: {ratio}"
                    );
                }
            }
        }
    }

    /// 純正の画質80の表は、規格の32%
    #[test]
    fn quality_80_is_as_fine_as_the_vendor() {
        let [luma, chroma] = scaled(percent(80));
        assert_eq!(luma[..8], [5, 4, 3, 5, 8, 13, 16, 20]);
        assert_eq!(chroma[..8], [5, 6, 8, 15, 32, 32, 32, 32]);
        assert_eq!(scaled(percent(100)), [[1; 64]; 2]);
    }

    #[test]
    fn profile_keeps_the_position_of_the_data() {
        let [plain, tagged] = [94, 95].map(|quality| Jpeg::new(64, 64, quality).header);
        assert_eq!(plain.len() % 64, tagged.len() % 64);
        // 区画の長さと、中のプロファイルの長さ
        let segment = u16::from_be_bytes([tagged[4], tagged[5]]) as usize;
        assert_eq!(tagged[4 + segment..][..4], [0xff, 0xdb, 0, 67]);
        let profile = &tagged[20..4 + segment];
        let length = u32::from_be_bytes(*profile.first_chunk().unwrap()) as usize;
        assert!(length <= profile.len() && length.is_multiple_of(4));
        for tag in profile[132..].chunks(12).take(9) {
            let [offset, size] =
                [4, 8].map(|at| u32::from_be_bytes(tag[at..at + 4].try_into().unwrap()) as usize);
            assert!(offset.is_multiple_of(4) && offset + size <= length);
        }
    }
}
