#!/bin/sh
# コンテナーの中でビルドし、本体へ送るファイルをout/に置く。
set -eu
cd "$(dirname "$0")"

tf_a_version=2.16.0
tf_a_sha256=c6b64929bc41877f657699f054cb3ead81c546a1221b691e448e506665eec9dd
linux_version=6.18.71
linux_sha256=d11c81147c62c5e79497a5b21c53e157cc76ffca768b677f52d8433664896536

if [ "${1-}" != inside ]; then
    podman build -q -t open-nanokvm-atx .
    # イメージに入るホスト名と日時を決めておき、同じコミットから同じイメージを作る
    exec podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src \
        --hostname build -e "KBUILD_BUILD_TIMESTAMP=$(git log -1 --format=%cI)" \
        -e "SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)" \
        open-nanokvm-atx ./build.sh inside
fi

# 前回の結果が残ると、消したパッチや日付の古いファイルが反映されないので、毎回展開し直す
unpack() {
    if [ ! -e "target/$1" ]; then
        curl -fLo "target/$1.part" "$2"
        mv "target/$1.part" "target/$1"
    fi
    echo "$3  target/$1" | sha256sum -c --quiet
    rm -rf "target/${1%.tar.*}"
    tar -xf "target/$1" -C target
}

tf_a=arm-trusted-firmware-$tf_a_version
linux=linux-$linux_version
mkdir -p target
unpack "$tf_a.tar.gz" "https://github.com/ARM-software/arm-trusted-firmware/archive/refs/tags/v$tf_a_version.tar.gz" "$tf_a_sha256"
unpack "$linux.tar.xz" "https://cdn.kernel.org/pub/linux/kernel/v6.x/$linux.tar.xz" "$linux_sha256"
export CARGO_HOME="$PWD/target/cargo" CROSS_COMPILE=aarch64-linux-gnu-

cp -a tf-a/plat "target/$tf_a"
# 日時が入ると、中身が同じでもコミットのたびに書き直すことになる
make -s -C "target/$tf_a" -j"$(nproc)" PLAT=ax630c BUILD_MESSAGE_TIMESTAMP='""' bl31

cargo build --release --locked --target aarch64-unknown-none-softfloat -p boot
aarch64-linux-gnu-objcopy -O binary target/aarch64-unknown-none-softfloat/release/boot target/boot.bin

cargo build --release --locked --target aarch64-unknown-linux-gnu \
    -p audio -p init -p server -p setup -p video

cp -a kernel/tree/. "target/$linux"
cat kernel/patches/*.patch | patch -d "target/$linux" -p1 -s
export ARCH=arm64
KCONFIG_ALLCONFIG="$PWD/kernel/config" make -s -C "target/$linux" allnoconfig
if grep '^CONFIG_' kernel/config | grep -vxFf "target/$linux/.config"; then
    echo "依存する設定が足りず、上の設定が消えた" >&2
    exit 1
fi
make -s -C "target/$linux" -j"$(nproc)" Image axera/nanokvm-pro-atx.dtb

bootimg() {
    cargo run -q --release --locked -p bootimg -- "$1" "out/$2.img"
}

mkdir -p out
bootimg "target/$tf_a/build/ax630c/release/bl31.bin" tf-a
bootimg target/boot.bin boot
bootimg "target/$linux/arch/arm64/boot/dts/axera/nanokvm-pro-atx.dtb" dtb
bootimg "target/$linux/arch/arm64/boot/Image" kernel
cp install.sh target/aarch64-unknown-linux-gnu/release/setup out/
