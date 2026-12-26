#!/bin/sh
# HDMIの取り込みからページまでを、取り込みと回路と音声のカードだけを代わりのものにして確かめる。
# コンテナーの中で動き、本体にもLANにも触らない。引数に名前を並べると、その項目だけを確かめる。
set -eu
cd "$(dirname "$0")/../.."
work=target/tests/video

if [ "${1-}" != inside ]; then
    podman build -q -t open-nanokvm-atx . >/dev/null
    podman build -q -t open-nanokvm-atx-video tests/video >/dev/null
    start() { podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src "$@"; }
    start -e JOBS open-nanokvm-atx-video tests/video/run.sh inside
    # WebRTCはループバックではつながらないので、外に出られないネットワークを作る
    network=$(podman network create --internal --disable-dns)
    trap 'podman network rm -f "$network" >/dev/null' EXIT
    start --network "$network" open-nanokvm-atx-video python3 -B tests/video/check.py "$work/bin" "$@"
    exit
fi

rustfmt --check --edition 2024 tests/video/*.rs
[ -z "$(gofmt -l tests/video)" ]
repo=$PWD
mkdir -p "$work"
cd "$work"
rm -rf bin crates server
mkdir -p bin crates/vc8000e/src

cp -R "$repo/crates/common" "$repo/crates/video" "$repo/crates/kvm" crates/
cp "$repo/crates/vc8000e/Cargo.toml" crates/vc8000e/
cp "$repo/tests/video/vc8000e.rs" crates/vc8000e/src/lib.rs
cp "$repo/tests/video/capture.rs" crates/video/src/
cp "$repo/tests/video/sound.rs" crates/kvm/src/capture.rs
sed -i 's/"event", "fs"/&, "time"/' crates/video/Cargo.toml
sed -i '/^rustix/d' crates/kvm/Cargo.toml crates/vc8000e/Cargo.toml
# ドライバーや目印のファイルは、起動したディレクトリーから探させる
sed -i 's|"/proc/|"|; s|"/run/kvm/|"|; s|"/run/nanokvm-video/|"|' crates/video/src/signal.rs
if grep '"/' crates/video/src/signal.rs; then
    echo "signal.rsに、置き換えられない場所がある" >&2
    exit 1
fi
sed 's|"boot", ||' "$repo/Cargo.toml" >Cargo.toml
cp "$repo/Cargo.lock" .
export CARGO_HOME="$repo/target/cargo" CARGO_BUILD_JOBS="${JOBS:-$(nproc)}"
cargo build -q
cp target/debug/nanokvm-video bin/

cp -R "$repo/server" .
mkdir server/viewer
cp "$repo/tests/video/viewer.go" server/viewer/
cp target/debug/libkvm.a server/dl_lib/
grep -rl --include='*.go' /proc/lt6911_info server |
    xargs sed -i 's|/proc/lt6911_info|/run/kvm/lt6911_info|; s|/run/nanokvm-video/|/run/kvm/|'
export GOTOOLCHAIN=local GOFLAGS=-modcacherw GOMODCACHE="$repo/target/go-mod" GOCACHE="$repo/target/go-build"
go -C server build -p "$CARGO_BUILD_JOBS" -buildvcs=false -o ../bin/ . ./viewer
