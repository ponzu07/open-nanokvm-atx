#!/bin/sh
# コンテナーの中でビルドし、結果をout/に置く。
# 部品の名前(build/の中のファイル名)を渡すと、その部品だけを作る。
set -eu
cd "$(dirname "$0")"

if [ "${1-}" = inside ]; then
    . build/lib.sh
    . "build/$2.sh"
    exit
fi

[ $# -gt 0 ] || set -- boot programs kernel edid usb units admin server web assistant pikvm base root licenses release
image=$(podman build -q -t open-nanokvm-atx .)
# ビルドの名前になる。コミットしていない変更があれば、同じコミットのほかのビルドと区別する
time=$(git log -1 --format=%ct)
[ -z "$(git status --porcelain)" ] || time=$(date +%s)
for part in "$@"; do
    echo "== $part"
    # rootだけは、arm64のプログラムを動かす仕組みを、コンテナーの中に登録する
    if [ "$part" = root ]; then set -- --cap-add SYS_ADMIN; else set --; fi
    # イメージに入るホスト名と日時を決めておき、同じコミットから同じイメージを作る
    podman run --rm "$@" --security-opt label=disable -v "$PWD:/src" -w /src \
        --hostname build -e "KBUILD_BUILD_TIMESTAMP=$(git log -1 --format=%cI)" \
        -e "SOURCE_DATE_EPOCH=$time" -e JOBS -e RELEASE \
        "$image" ./build.sh inside "$part"
done
