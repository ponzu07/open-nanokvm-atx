#!/bin/sh
# 作ったルートとカーネルを、手元のPCの中の基板(qemu)で起動して試す。先に./build.shを動かしておく。
# 使い方: tests/board/run.sh [場面...]    書かなければ全部。場面はtests/board/test.pyにある
set -eu
cd "$(dirname "$0")/../.."

if [ ! -e target/board/Image ] ||
    [ -n "$(find kernel tests/board/kernel target/stage/version -newer target/board/Image)" ]; then
    ./build.sh board
fi
image=$(podman build -q -t open-nanokvm-atx-board tests/board)
exec podman run --rm --network none --shm-size 4g --security-opt label=disable \
    -v "$PWD:/src" -w /src "$image" python3 -B tests/board/test.py "$@"
