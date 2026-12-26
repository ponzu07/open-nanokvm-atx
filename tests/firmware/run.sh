#!/bin/sh
# プログラムの控えと、分配チップのソースが手元にあるときだけ動かす。
set -eu
original=$(realpath "${1:?LT6911UXCのプログラムを指定する}")
splitter=$(realpath "${2:?LT86102のソースのディレクトリを指定する}")
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo build --locked -p hdmi-firmware
tool=target/debug/hdmi-firmware
"$tool" source "$original" "$work/lt6911uxc.asm"
"$tool" lt6911uxc "$work/lt6911uxc.asm" "$work/receiver.bin"
cmp "$original" "$work/receiver.bin"
"$tool" lt86102 "$splitter/lt86102.asm" "$work/splitter.bin"

# 分配チップの8051エミュレーターのCPUだけを使う。
rustc --edition 2024 --crate-type lib --crate-name cpu "$splitter/src/cpu.rs" -o "$work/libcpu.rlib"
rustc --edition 2024 --extern "cpu=$work/libcpu.rlib" tests/firmware/timing.rs -o "$work/timing"
"$work/timing" "$work/receiver.bin"
