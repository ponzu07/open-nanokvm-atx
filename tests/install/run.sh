#!/bin/sh
# 導入のプログラムを、純正のシステムの代わりが入った、試験用の基板(tests/board)で試す。先に./build.shを動かしておく。
# 使い方: tests/install/run.sh [場面...]    書かなければ全部。場面はtests/install/test.pyにある
set -eu
cd "$(dirname "$0")/../.."

# 基板のカーネルには、リリースの版が入っている
if [ ! -e target/board/Image-stock ] ||
    [ -n "$(find kernel tests/board/kernel tests/install/stock.c target/stage/version -newer target/board/Image-stock)" ]; then
    ./build.sh board stock
fi
image=$(podman build -q -t open-nanokvm-atx-board tests/board)
exec podman run --rm --network none --shm-size 4g --security-opt label=disable \
    -v "$PWD:/src" -w /src "$image" python3 -B tests/install/test.py "$@"
