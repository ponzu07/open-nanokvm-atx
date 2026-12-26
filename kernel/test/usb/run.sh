#!/bin/sh
# USBのパッチを、QEMUの中でつないだKVMとPCで試す。先に./build.sh kernelで、パッチを当てた
# ソースを作っておく。カーネルをもう1つ作るので、数分かかる。
set -eu
cd "$(dirname "$0")/../../.."

if [ "${1-}" != inside ]; then
    image=$(podman build -q -t open-nanokvm-atx .)
    image=$(podman build -q -t open-nanokvm-atx-qemu - << EOF
FROM $image
RUN apt-get update && apt-get install -y --no-install-recommends qemu-system-arm
EOF
    )
    exec podman run --rm --network none --security-opt label=disable -v "$PWD:/src" -w /src \
        -e JOBS "$image" kernel/test/usb/run.sh inside
fi

test=target/usb-test
export ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu-
rm -rf "$test"
cp -a --reflink=auto "target/linux-$(sed -n 's/^linux_version=//p' build/kernel.sh)" "$test"
patch -d "$test" -p1 -s < kernel/test/usb/dummy_hcd.patch
cat kernel/config kernel/test/usb/config | grep -v INITRAMFS_SOURCE > "$test/test.config"
make -s -C "$test" KCONFIG_ALLCONFIG=test.config allnoconfig
make -s -C "$test" -j"${JOBS:-$(nproc)}" Image

"${CROSS_COMPILE}gcc" -static -O2 -Wall -Wextra -Wno-unused-result -Wno-sign-compare -D_GNU_SOURCE \
    -o "$test/test-init" kernel/test/usb/init.c
cat > "$test/test.list" << EOF
dir /dev 755 0 0
nod /dev/console 600 0 0 c 5 1
dir /proc 755 0 0
dir /sys 755 0 0
dir /config 755 0 0
file /init $test/test-init 755 0 0
EOF
"$test/usr/gen_init_cpio" "$test/test.list" > "$test/test.cpio"

timeout 600 qemu-system-aarch64 -M virt,gic-version=2 -cpu cortex-a53 -smp 2 -m 1024 -nographic \
    -no-reboot -net none -kernel "$test/arch/arm64/boot/Image" -initrd "$test/test.cpio" \
    -append 'console=ttyAMA0 quiet dummy_hcd.is_super_speed=0 usb-storage.delay_use=0' \
    | tee "$test/test.log"
grep -q '^PASSED' "$test/test.log"
