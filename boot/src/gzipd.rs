//! イメージの展開。CPUではなく、SoCの展開回路(GZIPD)が行う。

use core::arch::asm;

use crate::{fail, read, write};

const RESET_SET: u32 = 0x1003_4014;
const RESET_CLEAR: u32 = 0x1003_8014;
const RESETS: u32 = 0b11 << 10;

const BASE: u32 = 0x1041_0000;
const START: u32 = BASE + 0x04;
const OUTPUT: u32 = BASE + 0x08;
const OUTPUT_LAST: u32 = BASE + 0x0c;
const BLOCKS: u32 = BASE + 0x10;
const INPUT: u32 = BASE + 0x14;
const INPUT_LAST: u32 = BASE + 0x18;
const STATUS: u32 = BASE + 0x24;

/// 回路は、入力と出力のCRCも確かめる。
pub fn expand(from: u32, to: u32, end: u32) {
    const HEADER: u32 = 16;
    let kind = read(from); // 下位の16bitが形式の印、上位がブロックの数
    let output = read(from + 4);
    let input = read(from + 8);
    if kind & 0xffff != u32::from_le_bytes(*b"20\0\0") || output > end - to {
        fail("イメージの形が違う");
    }
    write(RESET_SET, RESETS);
    delay();
    write(RESET_CLEAR, RESETS);
    write(OUTPUT_LAST, output - 1);
    write(OUTPUT, to / 8);
    write(BLOCKS, kind & 0xffff_0000 | 16 << 11);
    write(INPUT, (from + HEADER) / 8);
    write(INPUT_LAST, input - HEADER - 1);
    write(START, 0x1f01);
    loop {
        match read(STATUS) & 0x1fd {
            0 => {}
            1 => return,
            _ => fail("展開できない"),
        }
    }
}

/// 10マイクロ秒待つ。
fn delay() {
    let start = clock();
    while clock() - start < 240 {}
}

/// 24MHzで進むカウンター。
fn clock() -> u64 {
    let value;
    // SAFETY: カウンターを読むだけ
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) value) };
    value
}
