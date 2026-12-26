#!/bin/sh
# 起動の流れを、手元のPCの中で確かめる。先に./build.sh bootを動かしておく。
set -eu
cd "$(dirname "$0")/../.."
image=$(podman build -q -t open-nanokvm-atx-boot tests/boot)
exec podman run --rm --network none --security-opt label=disable -v "$PWD:/src:ro" -w /src \
    "$image" python3 -B tests/boot/test.py
