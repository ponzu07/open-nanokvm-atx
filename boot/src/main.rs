//! U-Bootの代わりに動き、カーネルを起動する。
//!
//! eMMCとクロックは、SPLが設定したまま使う。途中で止まっても、TF-Aが動かした
//! ウォッチドッグが基板をリセットし、SPLがもう一方の側から起動する。

#![no_std]
#![no_main]
#![allow(unsafe_code)]

mod emmc;
mod gzipd;

use core::{
    arch::{asm, global_asm},
    panic::PanicInfo,
};

/// eMMCの中の位置(512バイト単位)。並びはdocs/boot.mdにある。
const DTB_A: u32 = 20224 * 2;
const DTB_B: u32 = 21248 * 2;
const KERNEL_A: u32 = 22272 * 2;
const KERNEL_B: u32 = 87808 * 2;

/// メモリーの先頭の1ページは、DDRの再学習が書き換えることがある。
const DTB: u32 = 0x4000_1000;
const DTB_END: u32 = 0x4004_0000; // ここからTF-Aがある
const KERNEL: u32 = 0x4020_0000;
/// 展開する前のイメージを読み込む場所。
const IMAGE: u32 = 0x5000_0000;

// EL1で、MMUとキャッシュが切れた状態で始まる。スタックは、この手前の空いている所を使う
global_asm!(
    ".section .text._start, \"ax\"",
    ".global _start",
    "_start:",
    "mov x0, {stack}",
    "mov sp, x0",
    "b {main}",
    stack = const 0x5c00_0000_u32,
    main = sym main,
);

extern "C" fn main() -> ! {
    // PCの電源ボタンとリセットボタンにつながる端子。カーネルが使い始めるまで、
    // 端子のプルアップで押したことにならないよう、プルのないGPIOの入力にしておく
    for pad in [0x0230_0060, 0x0230_4090] {
        write(pad, 6 << 16 | 3);
    }
    // SPLは、起動に使っている側をここに残す
    let is_b = read(0x0239_0024) & 1 << 3 != 0;
    load(if is_b { DTB_B } else { DTB_A }, DTB, DTB_END);
    load(if is_b { KERNEL_B } else { KERNEL_A }, KERNEL, IMAGE);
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

/// bootimgの作ったイメージを読み、`to`から`end`の手前までに展開する。
fn load(block: u32, to: u32, end: u32) {
    const HEADER: u32 = 1024;
    emmc::read_blocks(block, HEADER / 512, IMAGE);
    if read(IMAGE + 4) != 0x5554_3322 {
        fail("イメージがない");
    }
    let size = read(IMAGE + 12);
    let payload = IMAGE + HEADER;
    emmc::read_blocks(block + HEADER / 512, size.div_ceil(512), payload);
    gzipd::expand(payload, to, end);
}

/// 理由を残し、基板をリセットする。カーネルのログと同じ場所に同じ形で書くので、
/// install.sh logで読める。
fn fail(reason: &str) -> ! {
    const LOG: u32 = 0x480d_8000;
    let mut size = 0;
    for byte in ["boot: ", reason, "\n"]
        .iter()
        .flat_map(|text| text.bytes())
    {
        // SAFETY: デバイスツリーで、ログのために空けてあるメモリーに書く
        unsafe { ((LOG + 12 + size) as usize as *mut u8).write_volatile(byte) }
        size += 1;
    }
    write(LOG + 4, size);
    write(LOG + 8, size);
    write(LOG, 0x4347_4244);
    // SAFETY: PSCIのSYSTEM_RESETで、戻らない
    unsafe { asm!("smc 0", "b .", in("x0") 0x8400_0009_u64, options(noreturn)) }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    fail("panic")
}

fn read(address: u32) -> u32 {
    // SAFETY: このプログラムが読むのは、レジスターと、ほかに使う者のいないメモリーだけ
    unsafe { (address as usize as *const u32).read_volatile() }
}

fn write(address: u32, value: u32) {
    // SAFETY: このプログラムが書くのは、レジスターと、ログのために空けてあるメモリーだけ
    unsafe { (address as usize as *mut u32).write_volatile(value) }
}
