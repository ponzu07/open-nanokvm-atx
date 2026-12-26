#!/bin/sh
# 仮想ディスクを用意するプログラムの代わり
echo "mount_emmc.py $1" >>/run/below/commands
if [ -e /run/below/refusal ]; then
    cat /run/below/refusal >&2
    exit 1
fi
touch /exfat.img
