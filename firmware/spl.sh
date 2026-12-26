#!/bin/sh
# SipeedのSDKから初段だけをコンパイルする。配布物の作成と本体への書き込みは行わない。
set -eu

if [ "${1-}" != inside ]; then
    sdk=$(realpath "${1:?Sipeedのmaix_ax620e_sdkのディレクトリを指定する}")
    test -f "$sdk/boot/bl1/spl/Makefile"
    cd "$(dirname "$0")/.."
    mkdir -p target/firmware
    image=$(podman build -q -t open-nanokvm-atx .)
    exec podman run --rm --network none --security-opt label=disable \
        -v "$sdk:/sdk:ro" -v "$PWD/firmware:/scripts:ro" -v "$PWD/target/firmware:/out" \
        -e JOBS "$image" sh /scripts/spl.sh inside
fi

# SDKに残ったオブジェクトやビルド済みのライブラリーは使わない。
project=AX630C_emmc_arm64_k419_sipeed_nanokvm
cd /sdk
mkdir -p /tmp/sdk
find boot/bl1/board boot/bl1/common boot/bl1/core boot/bl1/driver boot/bl1/spl \
    -type f \( -name '*.c' -o -name '*.h' -o -name '*.S' -o -name '*.lds' \) \
    -exec cp --parents -t /tmp/sdk {} +
cp --parents -t /tmp/sdk boot/bl1/spl/Makefile build/color.mk build/config.mak \
    build/project.mak build/version.mak build/cross_arm64_glibc.mak \
    build/projects/common.mak build/projects/partition_tbl.mak build/projects/"$project"/*.mak

# 内蔵RAMの起動情報は0x700と0x740にある。ホストの最小ページより低い番地も有効。
cd /tmp/sdk/boot/bl1/spl
make -s -j"${JOBS:-4}" p="$project" CONFIG_PROJECT=AX620E_CFG CROSS=aarch64-linux-gnu- \
    CFLAGS='--param=min-pagesize=0 -ffreestanding' all
elf=spl_$project.axf
aarch64-linux-gnu-readelf -h "$elf" | grep -q 'Machine:.*AArch64'
aarch64-linux-gnu-nm --defined-only "$elf" > symbols
for name in _start main mc20e_ddr_init emmc_init_card; do
    grep -q " $name\$" symbols || { echo "$name が見つからない" >&2; exit 1; }
done
cp "$elf" /out/spl.elf
cp "spl_$project.bin" /out/spl.bin
