#!/bin/bash
# 純正のシステムの上で、rootで実行する。
#
#   install.sh try [名前]...  予備側に書き込んで試す。名前は証明書に加える
#   install.sh install        tryで動いたものを常用する。純正のシステムは予備側に残す
#   install.sh remove         純正だけの状態に戻す
#   install.sh log            前回のログを表示する
set -euo pipefail
cd "$(dirname "$0")"

# 起動に使う区画は2組ある。電源を入れたときは、いつもA側から起動する。
# 番号はA側のもので、B側はその次の番号
partition=/dev/mmcblk0p
tf_a=3
boot=5
optee=10
dtb=12
kernel=14
layout='mmcblk0:768K(spl),512K(ddrinit),256K(atf),256K(atf_b),1536K(uboot),1536K(uboot_b),1M(env),6M(logo),6M(logo_b),1M(optee),1M(optee_b),1M(dtb),1M(dtb_b),64M(kernel),64M(kernel_b),'
A=0
B=1
# 再起動を待っている間だけある
waiting=/run/open-nanokvm-atx

fail() {
    echo "$1" >&2
    exit 1
}

# 使われていないdtb_bの後ろ半分に、設定を置く
settings() {
    dd if=$partition$((dtb + B)) bs=512K skip=1 status=none | tr -d '\0'
}

installed() {
    [[ $(settings) = 'open-nanokvm-atx 1'* ]]
}

# 書いてよい本体かを確かめ、純正のシステムがある側を調べる
check() {
    [[ ! -e $waiting ]] || fail '再起動を待っている。再起動してからやり直す'
    grep -q ATX /proc/lt6911_info/version 2>/dev/null || fail 'NanoKVM-Pro ATXの純正のシステムではない'
    grep -qF "$layout" /proc/cmdline || fail '区画の並びが違う'
    case $(($(devmem 0x02390024) & 0xc)) in
    4) stock=$A ;;
    8) stock=$B ;;
    *) fail 'どちら側で動いているか分からない' ;;
    esac
    # OP-TEEは使わないが、壊れているとSPLが止まる
    local n parts=("$optee")
    installed || parts+=("$tf_a" "$boot" "$dtb" "$kernel")
    for n in "${parts[@]}"; do
        cmp -s $partition$((n + A)) $partition$((n + B)) || fail '両側が同じ純正の状態ではないので、上書きしない'
    done
}

# 区画の中身がファイルと同じかを調べる。位置は512KiB単位
same() {
    cmp -s -n "$(wc -c <"$1")" -i "0:$((${3-0} * 512 * 1024))" "$1" "$partition$2"
}

# 違うときだけ書き、読み戻して確かめる
write() {
    same "$@" && return
    dd if="$1" of="$partition$2" bs=512K seek="${3-0}" conv=notrunc,fsync status=none
    blockdev --flushbufs "$partition$2"
    same "$@" || fail "$partition$2に正しく書けていない"
}

# 途中で電源が切れても、起動できるか、もう一方の側へ移るように、カーネルから書く。
# ただし、bootとtf-aを書いている一瞬に切れると、SPLが止まる
write_new() {
    # ログインがあったという記録を消す。次のログインまでは、動いたことがないものとして扱う
    dd if=/dev/zero of=$partition$((dtb + B)) bs=64K seek=9 count=1 conv=notrunc,fsync status=none
    write kernel.img $((kernel + $1))
    write dtb.img $((dtb + $1))
    write boot.img $((boot + $1))
    write tf-a.img $((tf_a + $1))
}

# 純正の側を、もう一方の側へ写す。順番は、同じ理由でwrite_newの逆になる
copy_stock() {
    local other=$((1 - stock))
    write $partition$((tf_a + stock)) $((tf_a + other))
    write $partition$((boot + stock)) $((boot + other))
    head -c 512K $partition$((dtb + stock)) >"$file"
    write "$file" $((dtb + other))
    write $partition$((kernel + stock)) $((kernel + other))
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

# 次の再起動で、指定した側から起動させる。ビットの意味はdocs/boot.mdにある
next() {
    devmem 0x0239002C 32 $((0x14 << (1 - $1)))
    devmem 0x02390028 32 $((0x14 << $1))
}

start() {
    echo '再起動する。1分ほどしたら、今と同じアドレスをhttpsで開き、15分以内にログインする'
    settings | openssl x509 -noout -fingerprint -sha256
    devmem 0x480d8000 32 0 # 前回のログを消す
    touch "$waiting"
    next "$1"
    reboot
}

try() {
    check
    ((stock == A)) || fail '純正のシステムが予備側で動いている。常用中ならremoveし、電源を入れ直す'
    if installed; then
        echo '前回の設定を使う'
    else
        make_settings "$@" >"$file"
        truncate -s 512K "$file"
        write "$file" $((dtb + B)) 1
    fi
    write_new $B
    start $B
}

install() {
    check
    # bootとtf-aが動かないと、電源を入れ直しても戻れない。もう一方の側で動いたものだけを書く
    local other=$((1 - stock))
    { same tf-a.img $((tf_a + other)) && same boot.img $((boot + other)); } ||
        fail 'このbootとtf-aは動いたことがない。常用中ならremoveし、tryで確かめる'
    if ((stock == A)); then
        cmp -s -n 1 -i $((576 * 1024)):0 $partition$((dtb + B)) <(printf '\1') ||
            fail 'tryで起動したあと、誰もログインしていない'
        copy_stock
        next $B # この先で止まってもやり直せるように、純正の側が変わったことを残す
    fi
    write_new $A
    start $A
}

remove() {
    check
    installed || fail '入っていない'
    copy_stock
    write $partition$dtb $((dtb + B)) # 設定が消えるので、最後にする
    next $A
}

# カーネルのログは、電源を切らなければメモリーに残る。形式はLinuxのfs/pstore/ram_core.cにある
log() {
    local magic start size
    dd if=/dev/mem bs=4K skip=$((0x480d8)) count=16 of="$file" status=none
    read -r magic start size < <(od -An -t u4 -N 12 "$file")
    ((magic == 0x43474244)) || fail 'ログが残っていない'
    {
        # 一周していれば、書き込み位置から後ろのほうが古い
        ((size < 64 * 1024 - 12)) || tail -c +$((13 + start)) "$file"
        head -c $((12 + start)) "$file" | tail -c +13
    } | LC_ALL=C.UTF-8 sed 's/[[:cntrl:]]//g' # 端末を操作する文字を除く
}

case "${1-}" in
try | install | remove | log) ;;
*)
    sed -n '4,7s/^# *//p' install.sh
    exit
    ;;
esac
[[ $EUID = 0 ]] || fail 'rootで実行する'
# 秘密鍵を書くことがあるので、フラッシュには置かない
umask 077
file=$(mktemp -p /run)
trap 'rm "$file"' EXIT
"$@"
