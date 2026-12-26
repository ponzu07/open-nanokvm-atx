#!/bin/sh
# 公式のサーバーとページを検査する。検査は、ネットワークのないコンテナーで動く。
# ブラウザーを使う検査に失敗すると、その時の画面がtarget/tests/web/shots/に残る。
set -eu
cd "$(dirname "$0")/../.."
work="$PWD/target/tests/web"

case "${1-}" in
fetch)
    export GOTOOLCHAIN=local GOFLAGS=-modcacherw GOMODCACHE="$PWD/target/go-mod"
    go -C server mod download
    rm -rf "$work"
    mkdir -p "$work/shots"
    cp -a web "$work/page"
    pnpm -C "$work/page" install --frozen-lockfile --store-dir "$PWD/target/pnpm"
    exit
    ;;
check)
    export GOTOOLCHAIN=local GOMODCACHE="$PWD/target/go-mod" GOCACHE="$PWD/target/go-build"
    # 映像と音声は、公式のリポジトリにある、中身のないlibkvmで済ませる
    g++ -shared -fPIC -o "$work/libkvm.so" server/dl_lib/kvmimpl.cpp
    export CGO_LDFLAGS="-L$work" LD_LIBRARY_PATH="$work"
    [ -z "$(gofmt -l server | tee /dev/stderr)" ]
    go -C server vet ./...
    go -C server test -race ./...
    node --test 'web/src/**/*.test.mjs'
    pnpm -C "$work/page" lint

    # ここからは、ブラウザーを使う検査の準備。動く絵を渡すlibkvmに替え、コンテナーに作れない/procと/sysの場所も替える
    gcc -Wall -shared -fPIC -o "$work/libkvm.so" tests/web/libkvm.c -lopus -lm
    cp -a server "$work/source"
    grep -rlE '/proc/|/sys/kernel/config' --include='*.go' "$work/source" | xargs sed -i \
        -e 's#/proc/lt6911_info#/run/below/lt6911_info#' \
        -e 's#/proc/sys/kernel/random/boot_id#/run/below/boot_id#' \
        -e 's#/sys/kernel/config/usb_gadget#/run/below/usb_gadget#'
    go -C "$work/source" build -buildvcs=false -o "$work/server/" .
    pnpm -C "$work/page" build
    mv "$work/page/dist" "$work/server/web"
    exit
    ;;
esac

podman build -q -t open-nanokvm-atx .
image=$(podman build -q --target build tests/web)
run() {
    podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src \
        -e "GOMAXPROCS=${JOBS:-$(nproc)}" -e "RAYON_NUM_THREADS=${JOBS:-$(nproc)}" "$@"
}
run "$image" tests/web/run.sh fetch
run --network none "$image" tests/web/run.sh check

# プロセスの数を限ると、ブラウザーがときどき落ちる
image=$(podman build -q tests/web)
container=$(podman run -d --rm --systemd=always --network none --pids-limit -1 \
    --cap-add NET_ADMIN,NET_RAW,SYS_ADMIN --security-opt label=disable \
    -v "$PWD:/src:ro" -v "$work/shots:/shots" "$image")
trap 'podman rm -f -t 0 "$container" >/dev/null' EXIT
trap 'exit 1' INT TERM # dashは、Ctrl-Cで終わるときに上を呼ばない
podman exec "$container" sh /src/tests/web/unit.sh
podman exec "$container" nsenter --net=/run/netns/pc \
    node --test --test-concurrency=1 --test-force-exit --test-reporter=spec /src/tests/web/
