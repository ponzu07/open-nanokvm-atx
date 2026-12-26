//! 実機で確認したLT6911UXC。コード領域とデータ領域の境界はこの版に限る。
//! 呼び出し元に続く定数と分岐表を命令として読まない。
use crate::asm::{self, Instruction};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::ops::Range;

pub const SIZE: usize = 0x6000;
const REVISION: &str = "8e60ccb6c802b2f261d7e3daf47a6a36e3be5d755310614e5e89ee2b05d623a5";

const DATA: &[Range<usize>] = &[
    0x000e..0x0013,
    0x05a1..0x0b0f,
    0x1013..0x14ba,
    0x1e77..0x1ebb,
    0x1f45..0x1f4c,
    0x1f60..0x1f65,
    0x2b57..0x2dfa,
    0x3271..0x346a,
    0x3f22..0x4041,
    0x4783..0x486c,
    0x4aad..0x4b4b,
    0x4d40..0x4d48,
    0x573a..SIZE - 1,
];
const COPY_WORD: usize = 0x17f4;
const CASES: Range<usize> = 0x1e77..0x1eb3;
const DEFAULT: usize = 0x1eb5;

// 命令の動き、表示する文とカーネル側の読み方から付けた名前。
const NAMES: &[(usize, &str, &str)] = &[
    (0, "reset", "リセット"),
    (0x000b, "timer0_vector", "タイマー0"),
    (0x0013, "int1_vector", "外部割り込み1"),
    (0x0016, "read_video_timing", "HDMI入力のタイミングを読む"),
    (0x0b0f, "configure_output", "出力形式とレーン数の設定"),
    (
        0x150a,
        "copy_jumps",
        "メモリーの種類で選ぶ16通りの短いジャンプ",
    ),
    (0x158a, "copy_bytes", "メモリー間で転送する"),
    (
        COPY_WORD,
        "copy_u32",
        "呼び出し命令の直後の4バイトを転送し、その次から再開する",
    ),
    (
        0x1872,
        "dispatch_char",
        "戻り番地から3バイトずつ分岐表を読む",
    ),
    (0x1898, "clock_stable", "入力クロックが安定したときの処理"),
    (0x1c8a, "uart_printf", "書式を解釈してUARTに送る"),
    (
        0x2dfa,
        "input_color",
        "DVIとHDMI、RGBとYUV、色の範囲を判定する",
    ),
    (0x346a, "mipi_clock", "MIPIのバイトクロック"),
    (0x3997, "int1_handler", "入力クロックの変化を処理する"),
    (0x4041, "init_bridge", "チップの初期設定"),
    (0x4598, "check_registers", "バンク0x81の値を確認する"),
    (0x486c, "measure_rx", "受信周波数を測る"),
    (0x4a04, "check_input_clock", "入力の状態を確認する"),
    (0x4c70, "clock_ratio", "HDMIのクロック比の変化を調べる"),
    (0x4d01, "startup", "内部RAMを消去しスタックを設定する"),
    (0x4d48, "init_ram", "初期値の表を読む"),
    (
        0x4f1a,
        "publish_timing",
        "R7が0なら消去。横と縦の総数、有効画素数を公開する",
    ),
    (0x50db, "sync_polarity", "水平と垂直の同期信号の極性"),
    (0x54de, "delay_short", "R6とR7の回数だけ待つ"),
    (0x54fc, "main", "UART、タイマー、変換チップを初期化する"),
    (
        0x5505,
        "main_loop",
        "レジスターと入力の変化を繰り返し確かめる",
    ),
    (0x5525, "uart_putchar", "改行の前に復帰を送る"),
    (0x554c, "timer0_handler", "タイマー0の割り込み"),
    (0x5571, "init_state", "変数の初期値を設定してmainに入る"),
    (0x5596, "delay_long", "R6とR7の回数だけ待つ"),
    (0x56f1, "init_uart", "シリアルとタイマー1の設定"),
    (0x5712, "init_timer0", "タイマー0の設定"),
];

const REGISTERS: &[(u16, &str, &str)] = &[
    (0x0291, "input_htotal", "取得した水平の総数"),
    (0x0293, "input_width", "取得した横幅"),
    (0x029b, "input_vtotal", "取得した垂直の総数"),
    (0x029d, "input_height", "取得した高さ"),
    (0x8540, "measure_clock", "0x21でクロックの測定を開始"),
    (
        0x8548,
        "half_pclk",
        "ピクセルクロックの半分、上位バイトから",
    ),
    (0x85ea, "hactive", "有効な横幅"),
    (0x85f0, "vactive", "有効な高さ"),
    (0x86a3, "hdmi_signal", "0x55で安定、0x88で信号なし"),
    (0xd426, "htotal", "水平の総数"),
    (0xd432, "vtotal", "垂直の総数"),
];

fn word(image: &[u8], pc: usize) -> usize {
    u16::from_be_bytes([image[pc], image[pc + 1]]) as usize
}

fn instructions(image: &[u8]) -> Result<BTreeMap<usize, Instruction>> {
    let mut code = BTreeMap::new();
    let mut pc = 0;
    for range in DATA {
        while pc < range.start {
            let ins =
                asm::decode(image, pc).with_context(|| format!("命令を読めない: {pc:#06x}"))?;
            let literal = ins.name == "lcall" && ins.target == Some(COPY_WORD);
            let next = ins.next + if literal { 4 } else { 0 };
            code.insert(pc, ins);
            pc = next;
        }
        ensure!(pc == range.start, "命令とデータが重なる: {pc:#06x}");
        pc = range.end;
    }
    Ok(code)
}

fn labels(code: &BTreeMap<usize, Instruction>, image: &[u8]) -> Result<BTreeMap<usize, String>> {
    let mut names = BTreeMap::new();
    let mut calls = BTreeSet::new();
    for ins in code.values() {
        if let Some(dest) = ins.target {
            names.insert(dest, format!("l_{dest:04x}"));
            if matches!(ins.name, "lcall" | "acall") {
                calls.insert(dest);
            }
        }
    }
    for i in CASES.step_by(3).chain([DEFAULT]) {
        let dest = word(image, i);
        names.insert(dest, format!("format_{dest:04x}"));
    }
    for dest in calls {
        names.insert(dest, format!("f_{dest:04x}"));
    }
    for &(pc, name, _) in NAMES {
        names.insert(pc, name.into());
    }
    for dest in names.keys() {
        ensure!(
            code.contains_key(dest),
            "分岐先が命令の先頭ではない: {dest:#06x}"
        );
    }
    Ok(names)
}

/// 表示する文は直接読めるようにする。残りの定数は行ごとに16バイトまで。
fn data(out: &mut String, mut bytes: &[u8]) {
    let printable = |c: &u8| (0x20..=0x7e).contains(c) && *c != b'"';
    while !bytes.is_empty() {
        let run = bytes.iter().take_while(|v| printable(v)).count();
        if run >= 4 {
            writeln!(
                out,
                "    .ascii \"{}\"",
                std::str::from_utf8(&bytes[..run]).unwrap()
            )
            .unwrap();
            bytes = &bytes[run..];
        } else {
            let n = (1..bytes.len().min(16))
                .find(|&i| bytes[i..].get(..4).is_some_and(|s| s.iter().all(printable)))
                .unwrap_or(bytes.len().min(16));
            let values = bytes[..n]
                .iter()
                .map(|v| format!("0x{v:02x}"))
                .collect::<Vec<_>>();
            writeln!(out, "    .db {}", values.join(",")).unwrap();
            bytes = &bytes[n..];
        }
    }
}

fn listing(image: &[u8]) -> Result<String> {
    let mut code = instructions(image)?;
    let labels = labels(&code, image)?;
    let mut out = String::from(
        "; LT6911UXC。機能名は命令とログからの推定。末尾のCRCは組み立て時に計算する。\n",
    );
    writeln!(out, "; 元のSHA-256 {REVISION}\n")?;
    for &(addr, name, comment) in REGISTERS {
        writeln!(out, "{name:16} = 0x{addr:04x}    ; {comment}")?;
    }
    let mut pc = 0;
    while pc < SIZE - 1 {
        if let Some(ins) = code.get_mut(&pc) {
            if let Some(label) = labels.get(&pc) {
                if let Some((_, _, comment)) = NAMES.iter().find(|(a, _, _)| *a == pc) {
                    writeln!(out, "\n.org 0x{pc:04x}\n; {comment}")?;
                } else if label.starts_with("f_") {
                    writeln!(out, "\n.org 0x{pc:04x}")?;
                }
                writeln!(out, "{label}:")?;
            }
            if let Some(dest) = ins.target {
                *ins.operands.last_mut().unwrap() = labels[&dest].clone();
            }
            if image[pc] == 0x90 {
                let addr = word(image, pc + 1);
                if let Some((_, name, _)) = REGISTERS.iter().find(|(a, _, _)| *a as usize == addr) {
                    ins.operands[1] = format!("#{name}");
                }
            }
            writeln!(out, "    {}", ins.text())?;
            pc = ins.next;
            if ins.name == "lcall" && ins.target == Some(COPY_WORD) {
                data(&mut out, &image[pc..pc + 4]);
                pc += 4;
            }
        } else {
            let range = DATA
                .iter()
                .find(|r| r.start == pc)
                .context("データの境界が不正")?;
            if !image[range.clone()].iter().all(|&b| b == 0xff) {
                writeln!(out, "\n.org 0x{pc:04x}")?;
                if pc == CASES.start {
                    writeln!(
                        out,
                        "; 書式文字と分岐先。末尾は0と、どれにも合わないときの分岐先。"
                    )?;
                    for i in CASES.step_by(3) {
                        let dest = &labels[&word(image, i)];
                        let c = image[i + 2];
                        writeln!(
                            out,
                            "    .db >{dest},<{dest},0x{c:02x}    ; '{}'",
                            char::from(c)
                        )?;
                    }
                    let dest = &labels[&word(image, DEFAULT)];
                    writeln!(out, "    .db 0,0,>{dest},<{dest}")?;
                    pc = DEFAULT + 2;
                }
                data(&mut out, &image[pc..range.end]);
            }
            pc = range.end;
            if pc < SIZE - 1
                && !NAMES.iter().any(|(at, _, _)| *at == pc)
                && !labels.get(&pc).is_some_and(|s| s.starts_with("f_"))
            {
                writeln!(out, "\n.org 0x{pc:04x}")?;
            }
        }
    }
    Ok(out)
}

pub fn source(image: &[u8]) -> Result<String> {
    ensure!(image.len() == SIZE, "LT6911UXCのプログラムは{SIZE}バイト");
    ensure!(
        asm::crc8(&image[..SIZE - 1]) == image[SIZE - 1],
        "CRCが一致しない"
    );
    ensure!(
        Sha256::digest(image)
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
            == REVISION,
        "解析した版と異なる。命令とデータの境界が未確認"
    );
    let text = listing(image)?;
    ensure!(
        asm::assemble(&text, SIZE)? == image,
        "組み立て直した結果が一致しない"
    );
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_other_revisions() {
        assert!(source(&[0; 32]).is_err());
        let mut bytes = vec![0; SIZE];
        bytes[0] = 1;
        assert!(source(&bytes).unwrap_err().to_string().contains("CRC"));
        bytes[SIZE - 1] = asm::crc8(&bytes[..SIZE - 1]);
        assert!(source(&bytes).unwrap_err().to_string().contains("異なる"));
    }

    #[test]
    fn strings_and_binary_data() {
        let input = b"\x01\x02\nstring; abc\0\x80\xff\x00\"\x02number = %d";
        let mut text = String::new();
        data(&mut text, input);
        assert!(text.contains(".ascii \"string; abc\""));
        assert_eq!(&asm::assemble(&text, SIZE).unwrap()[..input.len()], input);
    }
}
