#!/bin/sh
# PCに見せる機器を決めるプログラムの代わり。サーバーが見る場所だけを、本体と同じように作る
gadget=/run/below/usb_gadget/g0

echo "usbdev.sh $1" >>/run/below/commands
rm -rf "$gadget"
mkdir -p /dev/shm/tmp "$gadget/configs/c.1"
case "$1" in
hid-only) touch /dev/shm/tmp/hid_only ;;
start | restart)
    rm -f /dev/shm/tmp/hid_only
    [ ! -e /boot/usb.ncm ] || mkdir "$gadget/configs/c.1/ncm.usb0"
    [ ! -e /boot/usb.uac2 ] || mkdir "$gadget/configs/c.1/uac2.usb0"
    if [ -e /boot/usb.disk0 ]; then
        mkdir -p "$gadget/configs/c.1/mass_storage.disk0/lun.0"
        cat /boot/usb.disk0 >"$gadget/configs/c.1/mass_storage.disk0/lun.0/file"
        echo 0 | tee "$gadget/configs/c.1/mass_storage.disk0/lun.0/ro" >"$gadget/configs/c.1/mass_storage.disk0/lun.0/cdrom"
    fi
    if [ -e /boot/usb.disk1.emmc ]; then
        mkdir -p "$gadget/functions/mass_storage.disk1/lun.0"
        echo /exfat.img >"$gadget/functions/mass_storage.disk1/lun.0/file"
    fi
    ;;
esac
