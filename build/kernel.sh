# カーネルとデバイスツリー
#
# カーネルに埋め込むinitは、このRELEASEと同じ名前のリリースを探す。だから、カーネルとプログラムは必ず組で動く
cargo build --release --locked --target aarch64-unknown-linux-gnu -p init
echo "$RELEASE" > "$stage/version"

linux_version=6.18.71
linux_sha256=d11c81147c62c5e79497a5b21c53e157cc76ffca768b677f52d8433664896536
linux=linux-$linux_version
unpack "$linux.tar.xz" "https://cdn.kernel.org/pub/linux/kernel/v6.x/$linux.tar.xz" "$linux_sha256"

cp -a kernel/tree/. "target/$linux"
cat kernel/patches/*.patch | patch -d "target/$linux" -p1 -s
export ARCH=arm64
KCONFIG_ALLCONFIG="$PWD/kernel/config" make -s -C "target/$linux" allnoconfig
if grep '^CONFIG_' kernel/config | grep -vxFf "target/$linux/.config"; then
    echo "依存する設定が足りず、上の設定が消えた" >&2
    exit 1
fi
make -s -C "target/$linux" -j"$jobs" Image axera/nanokvm-pro-atx.dtb
bootimg "target/$linux/arch/arm64/boot/dts/axera/nanokvm-pro-atx.dtb" dtb
bootimg "target/$linux/arch/arm64/boot/Image" kernel
