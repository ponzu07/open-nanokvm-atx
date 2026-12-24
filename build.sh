#!/bin/sh
# コンテナーの中でビルドし、本体へ送るファイルをout/に置く。
set -eu
cd "$(dirname "$0")"

version=6.18.71
sha256=d11c81147c62c5e79497a5b21c53e157cc76ffca768b677f52d8433664896536
tarball=target/linux-$version.tar.xz

if [ "${1-}" != inside ]; then
    podman build -q -t open-nanokvm-atx .
    # カーネルに入るホスト名と日時を決めておき、同じコミットから同じイメージを作る
    exec podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src \
        --hostname build -e "KBUILD_BUILD_TIMESTAMP=$(git log -1 --format=%cI)" \
        open-nanokvm-atx ./build.sh inside
fi

mkdir -p target
if [ ! -e "$tarball" ]; then
    curl -fLo "$tarball.part" "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$version.tar.xz"
    mv "$tarball.part" "$tarball"
fi
echo "$sha256  $tarball" | sha256sum -c --quiet

export CARGO_HOME="$PWD/target/cargo"
cargo build --release --locked --target aarch64-unknown-linux-gnu \
    -p audio -p init -p server -p setup -p video

# 前回の結果が残ると、消したパッチや日付の古いファイルが反映されないので、毎回作り直す
linux=target/linux-$version
rm -rf "$linux"
tar -xf "$tarball" -C target
cp -a kernel/tree/. "$linux"
cat kernel/patches/*.patch | patch -d "$linux" -p1 -s

export ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu-
KCONFIG_ALLCONFIG="$PWD/kernel/config" make -s -C "$linux" allnoconfig
if grep '^CONFIG_' kernel/config | grep -vxFf "$linux/.config"; then
    echo "依存する設定が足りず、上の設定が消えた" >&2
    exit 1
fi
make -s -C "$linux" -j"$(nproc)" Image axera/nanokvm-pro-atx.dtb

image=$linux/arch/arm64/boot/Image
# 純正のU-Bootは0x40200000に展開し、0x44200000からはOP-TEEが使う。
# 展開後の大きさは、Imageの先頭から16バイト目にある
if [ "$(od -An -t u8 -j 16 -N 8 "$image")" -gt $((64 << 20)) ]; then
    echo "カーネルが大きすぎる" >&2
    exit 1
fi

mkdir -p out
cargo run -q --release --locked -p bootimg -- "$image" out/kernel.img
cargo run -q --release --locked -p bootimg -- \
    "$linux/arch/arm64/boot/dts/axera/nanokvm-pro-atx.dtb" out/dtb.img
cp install.sh target/aarch64-unknown-linux-gnu/release/setup out/
