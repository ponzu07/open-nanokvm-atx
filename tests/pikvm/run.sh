#!/bin/sh
# PiKVMのモードの試験。エミュレーターの中で本体とPCを動かし、ブラウザーなどで利用者の役をする。
# 使い方: tests/pikvm/run.sh [場面...]    書かなければ全部。場面はtests/pikvm/test.pyにある
set -eu
cd "$(dirname "$0")/../.."
work=target/pikvm-test

# stale 結果 もとになるもの...: 結果がないか、もとの方が新しい
stale() {
    result=$1
    shift
    [ ! -e "$result" ] || [ -n "$(find "$@" -newer "$result" -print -quit)" ]
}

linux=target/linux-$(sed -n 's/^linux_version=//p' build/kernel.sh)
if [ "${INSIDE-}" != 1 ]; then
    if stale target/stage/licenses/pikvm.md pikvm build/pikvm.sh; then
        ./build.sh pikvm
    fi
    ./build.sh units
    if stale "$linux/arch/arm64/boot/Image" kernel build/kernel.sh; then
        # カーネルには、最初に動くプログラムも入る
        ./build.sh programs kernel
    fi
    image=$(podman build -q -t open-nanokvm-atx-pikvm-test tests/pikvm)
    # SYS_ADMINは、arm64のプログラムを動かす登録と、試験を通信から切り離すのに、
    # NET_ADMINは、切り離した中にLANを作るのに要る
    exec podman run --rm --cap-add SYS_ADMIN,NET_ADMIN --device /dev/net/tun --shm-size 1g \
        --security-opt label=disable -v "$PWD:/src" -w /src -e JOBS -e INSIDE=1 "$image" tests/pikvm/run.sh "$@"
fi

stage=target/stage
export ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu-
mkdir -p "$work"

echo "== Debian"
if stale "$work/root.tar" root/depends; then
    # arm64のプログラムを動かす登録。マウントしている間だけ残るので、ほかのコンテナーのものには頼らない
    mount -t binfmt_misc binfmt_misc /proc/sys/fs/binfmt_misc
    arch-test arm64 > /dev/null ||
        printf '%s' ':qemu-aarch64:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\xb7\x00:\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/usr/bin/qemu-aarch64:OCPF' > /proc/sys/fs/binfmt_misc/register
    TAR_OPTIONS=--xattrs-exclude=security.selinux \
    mmdebstrap --mode=root --architecture=arm64 --variant=minbase --skip=output/dev \
        --include="busybox-static,$(sed 's/#.*//' root/depends | xargs | tr ' ' ,)" \
        --format=tar trixie "$work/root.new" 2> "$work/debian.log" || { tail -40 "$work/debian.log" >&2; exit 1; }
    mv "$work/root.new" "$work/root.tar"
fi

echo "== カーネル"
if stale "$work/Image" "$linux/arch/arm64/boot/Image" tests/usb/*kernel* tests/usb/init* tests/pikvm/kernel.config; then
    tar -xf "$work/root.tar" -C "$work" --strip-components=3 ./usr/bin/busybox
    rm -rf "$work/linux"
    cp -a "$linux" "$work/linux"
    patch -d "$work/linux" -p1 -s < tests/usb/kernel.patch
    { grep -v '^CONFIG_INITRAMFS_SOURCE=' kernel/config; cat tests/usb/kernel.config tests/pikvm/kernel.config; } > "$work/config"
    KCONFIG_ALLCONFIG="$PWD/$work/config" make -s -C "$work/linux" allnoconfig
    if grep -h '^CONFIG_' tests/usb/kernel.config tests/pikvm/kernel.config | grep -vxFf "$work/linux/.config"; then
        echo "依存する設定が足りず、上の設定が消えた" >&2
        exit 1
    fi
    make -s -C "$work/linux" -j"${JOBS:-$(nproc)}" Image
    cp "$work/linux/arch/arm64/boot/Image" "$work/"
fi

echo "== ディスク"
# 本体と同じ形。純正のルートの中に、自作のシステムのルートがある
disk=/tmp/disk
root=$disk/open-nanokvm-atx/root
release=$root/var/lib/open-nanokvm-atx/releases/test
mkdir -p "$release" "$disk/data" "$root/stock" "$root/data" "$root/etc/kvm" "$root/etc/open-nanokvm-atx"
tar -xf "$work/root.tar" -C "$root"
cp -a "$stage/pikvm" "$stage/systemd" "$release/"
chown -R 0:0 "$release"
echo test > "$release/version"
sed '/^#/d' root/links | while read -r link target; do
    mkdir -p "$(dirname "$root$link")"
    ln -s "/run/open-nanokvm-atx/release/$target" "$root$link"
done
units=$root/etc/systemd/system
# PiKVMのほかのユニットは動かさない。Debianのnginxは、本体でも止めてある
for unit in "$stage"/systemd/system/*.* /nginx.service; do
    case ${unit##*/} in
        *pikvm* | kvmd* | *.wants) ;;
        *) ln -sf /dev/null "$units/${unit##*/}" ;;
    esac
done
# 利用者が有効にするまで、SSHは止まっている
rm "$units/multi-user.target.wants/ssh.service"
mkdir "$root/pikvm-test"
cp tests/pikvm/vm/* "$root/pikvm-test/"
for unit in test-hardware test-video test-agent; do
    ln -s "/pikvm-test/$unit.service" "$units/"
    ln -s "/pikvm-test/$unit.service" "$units/multi-user.target.wants/"
done
cat > "$root/etc/systemd/network/lan.network" <<END
[Match]
Name=eth0
[Network]
Address=192.0.2.2/24
Gateway=192.0.2.1
END
echo '/dev/vda / ext4 noatime 0 1
/stock/data /data none bind,rw,noauto,X-kvmd.otgmsd-root=/data 0 0' > "$root/etc/fstab"
ln -s /usr/lib/systemd/system/systemd-networkd.service "$units/multi-user.target.wants/"
# 土台のパッケージが作るグループ
echo 'kvmd:x:990:' >> "$root/etc/group"
printf pikvm > "$root/etc/open-nanokvm-atx/server.txt"
python3 -B tests/pikvm/test.py prepare "$root/pikvm-test"
mv "$root/pikvm-test/pwd" "$root/etc/kvm/"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 -subj /CN=kvm \
    -keyout "$root/etc/kvm/server.key" -out "$root/etc/kvm/server.crt" 2> /dev/null
chmod 600 "$root/etc/kvm/pwd" "$root/etc/kvm/server.key"
rm -f "$work/disk.img" "$work/console.log"
# 純正のファイルシステムと同じ機能だけを付ける
mke2fs -q -t ext4 -I 256 -O none,has_journal,ext_attr,filetype,meta_bg,extent,sparse_super,large_file,uninit_bg \
    -d "$disk" "$work/disk.img" 8G

echo "== 試験"
exec unshare --net sh -euc '
    ip link set lo up
    ip tuntap add lan mode tap
    ip address add 192.0.2.1/24 dev lan
    ip link set lan up
    exec timeout 7200 python3 -B tests/pikvm/test.py "$@"' sh "$@"
