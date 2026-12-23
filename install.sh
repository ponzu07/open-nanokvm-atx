#!/bin/bash
# 純正のシステムの上で、rootで実行する。
#
#   install.sh try [名前]...  予備側に書き込み、1回だけ起動する。名前は証明書に加える
#   install.sh log            前回試したときのログを表示する
#   install.sh remove         予備側を元に戻す
set -euo pipefail
cd "$(dirname "$0")"

dtb=/dev/mmcblk0p12
dtb_b=/dev/mmcblk0p13
kernel=/dev/mmcblk0p14
kernel_b=/dev/mmcblk0p15
layout='mmcblk0:768K(spl),512K(ddrinit),256K(atf),256K(atf_b),1536K(uboot),1536K(uboot_b),1M(env),6M(logo),6M(logo_b),1M(optee),1M(optee_b),1M(dtb),1M(dtb_b),64M(kernel),64M(kernel_b),'

fail() {
    echo "$1" >&2
    exit 1
}

check() {
    [[ $EUID = 0 ]] || fail 'rootで実行する'
    grep -q ATX /proc/lt6911_info/version 2>/dev/null || fail 'NanoKVM-Pro ATXの純正のシステムではない'
    grep -qF "$layout" /proc/cmdline || fail '区画の並びが違う'
    ((($(devmem 0x02390024) & 0xc) == 0x4)) || fail '予備側から起動している'
}

# dtb_bの後ろ半分に置いた設定
settings() {
    dd if=$dtb_b bs=512K skip=1 status=none | tr -d '\0'
}

installed() {
    [[ $(settings) = 'open-nanokvm-atx 1'* ]]
}

# 区画に書き、読み戻して確かめる。位置は512KiB単位
write() {
    local from=$1 to=$2 position=$3
    dd if="$from" of="$to" bs=512K seek="$position" conv=notrunc,fsync status=none
    blockdev --flushbufs "$to"
    cmp -n "$(wc -c <"$from")" -i "0:$((position * 512 * 1024))" "$from" "$to" ||
        fail "${to}に正しく書けていない"
}

make_settings() {
    local password again addresses
    IFS= read -rsp 'ログインに使うパスワード(8文字以上): ' password
    echo >&2
    IFS= read -rsp 'もう一度: ' again
    echo >&2
    [[ $password = "$again" ]] || fail '一致しない'
    mapfile -t addresses < <(ip -4 -o addr show dev eth0 | awk '{ print $4 }')
    printf '%s\n' "$password" |
        ./setup "$(hostname)" "$(</sys/class/net/eth0/address)" "${addresses[@]%/*}" "$@"
    if [[ -e /boot/eth.nodhcp ]]; then # 純正で固定IPにしている
        echo "address ${addresses[0]} $(ip -4 route show default dev eth0 | awk '{ print $3 }')"
    fi
}

try() {
    check
    # 予備側の起動では、ATF、U-Boot、OP-TEEも予備の区画から読まれる
    for n in 3 5 10; do
        cmp -s /dev/mmcblk0p$n /dev/mmcblk0p$((n + 1)) ||
            fail '予備側のブートローダーが純正の写しではない'
    done
    if installed; then
        echo '前回の設定を使う'
    else
        { cmp -s $kernel $kernel_b && cmp -s $dtb $dtb_b; } ||
            fail '予備側が純正の写しではないので、上書きしない'
        # 秘密鍵が入るので、フラッシュには残さない
        umask 077
        file=$(mktemp -p /run)
        trap 'rm "$file"' EXIT
        make_settings "$@" >"$file"
        truncate -s 512K "$file"
        write "$file" $dtb_b 1
    fi
    write kernel.img $kernel_b 0
    write dtb.img $dtb_b 0

    echo '再起動する。1分ほどしたら、今と同じアドレスをhttpsで開く'
    settings | openssl x509 -noout -fingerprint -sha256
    devmem 0x480d8000 32 0 # 前回のログを消す
    # 次の1回だけ、予備側から起動させる
    devmem 0x0239002C 32 0x04
    devmem 0x02390028 32 0x28
    reboot
}

# カーネルのログは、電源を切らなければメモリーに残る。形式はLinuxのfs/pstore/ram_core.cにある
log() {
    [[ $EUID = 0 ]] || fail 'rootで実行する'
    local magic start size
    umask 077
    file=$(mktemp -p /run)
    trap 'rm "$file"' EXIT
    dd if=/dev/mem bs=4K skip=$((0x480d8)) count=16 of="$file" status=none
    read -r magic start size < <(od -An -t u4 -N 12 "$file")
    ((magic == 0x43474244)) || fail 'ログが残っていない'
    # 一周していれば、書き込み位置から後ろのほうが古い
    ((size < 64 * 1024 - 12)) || tail -c +$((13 + start)) "$file"
    head -c $((12 + start)) "$file" | tail -c +13
}

# 最後にdtb_bを書くと設定が消えて、入っていない状態になる
remove() {
    check
    installed || fail '入っていない'
    write $kernel $kernel_b 0
    write $dtb $dtb_b 0
}

case "${1-}" in
try | remove) "$@" ;;
log) log | LC_ALL=C.UTF-8 sed 's/[[:cntrl:]]//g' ;; # 端末を操作する文字を除く
*) sed -n '4,6s/^# *//p' install.sh ;;
esac
