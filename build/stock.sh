# 純正のシステムの代わり(tests/install)のカーネル。試験用の基板のカーネルを作ったあとの木を写して変える
linux=target/linux-stock
rm -rf "$linux"
cp -a --reflink=auto target/linux-board "$linux"

cp tests/install/stock.c "$linux/drivers/misc/"
echo 'obj-y += stock.o' >> "$linux/drivers/misc/Makefile"
# /proc/lt6911_infoは、stock.cが作る
sed -i 's/^CONFIG_LT6911_MANAGE=y/CONFIG_LT6911_MANAGE=n/' "$linux/.config"
export ARCH=arm64
make -s -C "$linux" olddefconfig
make -s -C "$linux" -j"$jobs" Image
install -D "$linux/arch/arm64/boot/Image" target/board/Image-stock
