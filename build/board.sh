# 試験用の基板(tests/board)のカーネル。本物のカーネルを作ったあとの木を写し、tests/board/kernelの分だけ変える
linux=target/linux-board
rm -rf "$linux"
cp -a --reflink=auto "target/linux-$(sed -n 's/^linux_version=//p' build/kernel.sh)" "$linux"

cp tests/board/kernel/fakesoc.c "$linux/drivers/misc/"
echo 'obj-y += fakesoc.o' >> "$linux/drivers/misc/Makefile"
patch -d "$linux" -p1 -s < tests/board/kernel/virtio-blk.patch
cp tests/board/kernel/board.dts "$linux/arch/arm64/boot/dts/axera/"
cat kernel/config tests/board/kernel/config > "$linux/board.config"
export ARCH=arm64
KCONFIG_ALLCONFIG=board.config make -s -C "$linux" allnoconfig
if grep '^CONFIG_' tests/board/kernel/config | grep -vxFf "$linux/.config"; then
    echo "依存する設定が足りず、上の設定が消えた" >&2
    exit 1
fi
make -s -C "$linux" -j"$jobs" Image axera/board.dtb
install -Dt target/board "$linux/arch/arm64/boot/Image" "$linux/arch/arm64/boot/dts/axera/board.dtb"
aarch64-linux-gnu-gcc -nostdlib -static -Wl,-Ttext=0x40100000 -o target/board/start.elf tests/board/kernel/start.S
