//! TF-Aの中に入っていて、TF-Aの次に動き、リリースを1つ選んでカーネルを起動する。
//!
//! eMMCとクロックは、SPLが設定したまま使う。途中で止まっても、TF-Aが動かした
//! ウォッチドッグが基板をリセットし、SPLがもう一方の側から起動する。

#![no_std]
#![no_main]
#![allow(unsafe_code)]

mod button;
mod emmc;
mod gzipd;
mod log;

use core::{
    arch::{asm, global_asm},
    panic::PanicInfo,
};

use layout::image;

/// メモリーの先頭の1ページは、DDRの再学習が書き換えることがある。
const DTB: u32 = 0x4000_1000;
const DTB_END: u32 = 0x4004_0000; // ここからTF-Aがある
const KERNEL: u32 = 0x4020_0000;
const KERNEL_END: u32 = 0x4800_0000; // ここから、純正とこちらのログがある
/// 展開する前のイメージを読み込む場所。
const IMAGE: u32 = 0x5000_0000;

// EL1で、MMUとキャッシュが切れた状態で始まる。スタックは、この手前の空いている所を使う
global_asm!(
    ".section .text._start, \"ax\"",
    ".global _start",
    "_start:",
    "mov x9, {stack}",
    "mov sp, x9",
    "b {main}",
    stack = const 0x5c00_0000_u32,
    main = sym main,
);

/// 引数は、TF-Aが動かし直す前のウォッチドッグの様子。動いているか、期限、残り、クロックの選択。
extern "C" fn main(running: u32, limit: u32, left: u32, clocks: u32) -> ! {
    // PCの電源ボタンとリセットボタンにつながる端子。カーネルが使い始めるまで、
    // 端子のプルアップで押したことにならないよう、プルのないGPIOの入力にしておく
    for pad in [0x0230_0060, 0x0230_4090] {
        write(pad, 6 << 16 | 3);
    }

    let flags = read(layout::FLAGS);
    if flags & layout::STARTED == 0 {
        write(layout::FLAGS_SET, layout::STARTED);
        let pressed = button::pressed();
        // 電源を入れたとき、SPLの前からウォッチドッグが動いているかは、ここに残すほかに知る方法がない
        log::text("boot: FLAGS, USR, WDT0:");
        for value in [flags, pressed.into(), running, limit, left, clocks] {
            log::number(value);
        }
        log::text("\n");
        if pressed {
            // 押したままの純正は、起動せずにeMMCをUSBディスクとして見せることがある
            button::wait_for_release();
            // 「起動してよい」の印はSPLが消しているので、もう一方の側に移る。そこには純正がある。
            // 次からはSTARTEDが立っているので、ボタンが壊れていても、行き来を繰り返さない
            reset();
        }
    }

    let trial = flags & layout::TRIAL != 0;
    if trial {
        // 試すのは一度だけ。うまく起動しなければ、A側なら1つ前のリリースに、B側なら純正に戻る
        if flags & layout::SLOT_B == 0 {
            write(layout::FLAGS_SET, layout::A_OK);
        }
        write(layout::FLAGS_CLEAR, layout::TRIAL);
    }
    let Some(area) = layout::choose(&layout::AREAS.map(record), trial) else {
        fail("リリースがない");
    };
    let area = layout::AREAS[area];
    load(
        area + layout::DTB,
        layout::KERNEL - layout::DTB,
        DTB,
        DTB_END,
    );
    load(
        area + layout::KERNEL,
        layout::AREA_SIZE - layout::KERNEL,
        KERNEL,
        KERNEL_END,
    );
    // SAFETY: カーネルとデバイスツリーは、ビルドで作ったものをそのまま展開してある。
    // 決まりはLinuxのDocumentation/arch/arm64/booting.rstにある
    unsafe {
        asm!(
            "ic iallu",
            "dsb sy",
            "isb",
            "br {kernel}",
            kernel = in(reg) u64::from(KERNEL),
            in("x0") u64::from(DTB),
            in("x1") 0_u64,
            in("x2") 0_u64,
            in("x3") 0_u64,
            options(noreturn),
        )
    }
}

fn record(area: u32) -> Option<layout::Record> {
    emmc::read_blocks(area, layout::DTB, IMAGE);
    let words: [u32; 128] = core::array::from_fn(|index| read(IMAGE + index as u32 * 4));
    layout::Record::read(&words.map(u32::to_le_bytes))
}

/// bootimgの作ったイメージを`from`から`blocks`の中で読み、`to`から`end`の手前までに展開する。
fn load(from: u32, blocks: u32, to: u32, end: u32) {
    const HEADER: u32 = image::HEADER as u32;
    emmc::read_blocks(from, HEADER / 512, IMAGE);
    let (magic, value) = image::MAGIC;
    let size = read(IMAGE + image::LENGTH as u32 * 4);
    if read(IMAGE + magic as u32 * 4) != value || !(1..=blocks * 512 - HEADER).contains(&size) {
        fail("イメージがない");
    }
    let data = IMAGE + HEADER;
    emmc::read_blocks(from + HEADER / 512, size.div_ceil(512), data);
    gzipd::expand(data, to, end);
}

/// 理由を残し、基板をリセットする。
fn fail(reason: &str) -> ! {
    log::text("boot: ");
    log::text(reason);
    log::text("\n");
    reset()
}

fn reset() -> ! {
    // SAFETY: PSCIのSYSTEM_RESETで、戻らない
    unsafe { asm!("smc 0", "b .", in("x0") 0x8400_0009_u64, options(noreturn)) }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    fail("panic")
}

fn delay(microseconds: u64) {
    let start = clock();
    while clock() - start < microseconds * 24 {}
}

/// 24MHzで進むカウンター。
fn clock() -> u64 {
    let value;
    // SAFETY: カウンターを読むだけ
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) value) };
    value
}

fn read(address: u32) -> u32 {
    // SAFETY: このプログラムが読むのは、レジスターと、ほかに使う者のいないメモリーだけ
    unsafe { (address as usize as *const u32).read_volatile() }
}

fn write(address: u32, value: u32) {
    // SAFETY: このプログラムが書くのは、レジスターと、ログのために空けてあるメモリーだけ
    unsafe { (address as usize as *mut u32).write_volatile(value) }
}
