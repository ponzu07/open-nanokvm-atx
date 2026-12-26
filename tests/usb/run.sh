#!/bin/sh
# USBまわりの試験。エミュレーターの中で、1つのカーネルに本体とPCの両方の役をさせる。
# 使い方: tests/usb/run.sh
set -eu
cd "$(dirname "$0")/../.."
work=target/usbdev-test

# stale 結果 もとになるもの...: 結果がないか、もとの方が新しい
stale() {
    result=$1
    shift
    [ ! -e "$result" ] || [ -n "$(find "$@" -newer "$result" -print -quit)" ]
}

linux=target/linux-$(sed -n 's/^linux_version=//p' build/kernel.sh)
if [ "${1-}" != inside ]; then
    ./build.sh programs server usb units
    if stale "$linux/arch/arm64/boot/Image" kernel build/kernel.sh; then
        ./build.sh kernel
    fi
    image=$(podman build -q -t open-nanokvm-atx-usb-test tests/usb)
    # SYS_ADMINは、arm64のプログラムを動かす登録と、試験を通信から切り離すのに要る
    exec podman run --rm --cap-add SYS_ADMIN --security-opt label=disable \
        -v "$PWD:/src" -w /src -e JOBS "$image" tests/usb/run.sh inside
fi

mkdir -p "$work"

echo "== Debian"
if stale "$work/root.tar" tests/usb/run.sh; then
    if ! arch-test arm64 > /dev/null; then
        mount -t binfmt_misc binfmt_misc /proc/sys/fs/binfmt_misc
        printf '%s' ':qemu-aarch64:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\xb7\x00:\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/usr/bin/qemu-aarch64:OCPF' > /proc/sys/fs/binfmt_misc/register
    fi
    TAR_OPTIONS=--xattrs-exclude=security.selinux \
    mmdebstrap --mode=root --architecture=arm64 --variant=minbase --skip=output/dev \
        --include=alsa-utils,busybox-static,dbus,exfatprogs,iproute2,libopus0,nftables,python3,systemd-sysv,udev \
        trixie "$work/new.tar"
    # 失敗しても、空のファイルが残る
    mv "$work/new.tar" "$work/root.tar"
fi

# 本体と同じ形のディスク。純正のルートの中に、自作のシステムのルートがある
disk=/tmp/disk
root=$disk/open-nanokvm-atx/root
mkdir -p "$root" "$disk/data" "$root/stock" "$root/data" "$root/boot" "$root/etc/kvm" "$root/etc/open-nanokvm-atx"
tar -xf "$work/root.tar" -C "$root"
cp "$root/usr/bin/busybox" "$work/"
mkdir -p "$root/var/lib/open-nanokvm-atx/releases"
cp -a target/stage "$root/var/lib/open-nanokvm-atx/releases/test"
# ほかの部品は、ここにないものを使うので始めない
find "$root/var/lib/open-nanokvm-atx/releases/test/systemd" -type l ! -name 'usbdev*' ! -name nanokvm.service -delete
# ログインなしで操作する
printf '%s\n' 'proto: http' 'port: {http: 80, https: 443}' 'authentication: disable' > "$root/etc/kvm/server.yaml"
sed '/^#/d' root/links | while read -r link target; do
    mkdir -p "$(dirname "$root$link")"
    ln -s "/run/open-nanokvm-atx/release/$target" "$root$link"
done
echo 0123456789abcdef > "$disk/device_key"
ln -s stock/device_key "$root/device_key"
cat > "$root/etc/fstab" <<END
/dev/vda     /      ext4  noatime,errors=remount-ro  0 1
/stock/data  /data  none  bind,rw,noauto             0 0
END
echo 'kvmd:x:990:' >> "$root/etc/group"
cp tests/usb/test.py "$root/"
cp tests/usb/usb-test.service "$root/etc/systemd/system/"
mkdir -p "$root/etc/systemd/system/multi-user.target.wants"
ln -s /etc/systemd/system/usb-test.service /usr/lib/systemd/system/systemd-networkd.service \
    "$root/etc/systemd/system/multi-user.target.wants/"

echo "== カーネル"
if stale "$work/Image" "$linux/arch/arm64/boot/Image" tests/usb/*kernel* tests/usb/init*; then
    rm -rf "$work/linux"
    cp -a "$linux" "$work/linux"
    patch -d "$work/linux" -p1 -s < tests/usb/kernel.patch
    { grep -v '^CONFIG_INITRAMFS_SOURCE=' kernel/config; cat tests/usb/kernel.config; } > "$work/config"
    export ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu-
    KCONFIG_ALLCONFIG="$PWD/$work/config" make -s -C "$work/linux" allnoconfig
    if grep '^CONFIG_' tests/usb/kernel.config | grep -vxFf "$work/linux/.config"; then
        echo "依存する設定が足りず、上の設定が消えた" >&2
        exit 1
    fi
    make -s -C "$work/linux" -j"${JOBS:-$(nproc)}" Image
    cp "$work/linux/arch/arm64/boot/Image" "$work/"
fi

echo "== 試験"
rm -f "$work/disk.img"
# 純正のファイルシステムと同じ機能だけを付ける
mke2fs -q -t ext4 -I 256 -O none,has_journal,ext_attr,filetype,meta_bg,extent,sparse_super,large_file,uninit_bg \
    -d "$disk" "$work/disk.img" 24G
# 時計を、実行した命令の数で進める。このPCがほかの仕事で忙しくても、中の時間では間に合う
unshare --net timeout 3600 qemu-system-aarch64 -M virt -cpu cortex-a53 -smp 2 -m 1G -nic none -icount shift=0,sleep=off \
    -kernel "$work/Image" -append "console=ttyAMA0 loglevel=1 net.ifnames=0 systemd.getty_auto=no systemd.show_status=no" \
    -drive "if=none,id=disk,format=raw,cache=unsafe,file=$work/disk.img" -device virtio-blk-device,drive=disk \
    -display none -monitor none -serial stdio | tee "$work/log"
grep -q '^すべてよい' "$work/log"
