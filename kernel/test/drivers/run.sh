#!/bin/sh
# HDMI受信チップと温度センサーのドライバーを、カーネルも実機も使わずに試す。-vで、ドライバーの
# ログも出す。
set -eu
cd "$(dirname "$0")"

work=$(mktemp -d)
trap 'rm -r "$work"' EXIT

# ドライバーが取り込むlinux/の見出しは、テストの中の代用品で足りるので、空にする。
drivers=../../tree/drivers
sed -n 's|^#include <\(linux/.*\)>|\1|p' $drivers/misc/lt6911-manage.c $drivers/thermal/axera_thermal.c |
    while read -r header; do
        mkdir -p "$work/${header%/*}"
        : > "$work/$header"
    done
for test in *.c; do
    cc -std=gnu11 -funsigned-char -ftrivial-auto-var-init=pattern -O1 -g -Wall -Wextra \
        -Wno-unused-parameter -Wno-sign-compare -Wno-missing-field-initializers -D_GNU_SOURCE \
        -I"$work" -I$drivers/misc -I$drivers/thermal -o "$work/test" "$test"
    "$work/test" "$@"
done
