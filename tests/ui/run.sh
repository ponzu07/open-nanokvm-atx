#!/bin/sh
# 公式のサーバーが画面のプログラムを呼ぶGoのコードを、変えずに、本体用のnanokvm-uiと話させる
set -eu
cd "$(dirname "$0")/../.."

if [ "${1-}" != inside ]; then
    image=$(podman build -q -t open-nanokvm-atx .)
    run() { podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src -e JOBS "$@"; }
    run "$image" sh -c '. build/lib.sh
        cargo build --release --locked --target aarch64-unknown-linux-gnu -p nanokvm-ui'
    run --network none "$image" tests/ui/run.sh inside
    exit
fi

mkdir -p /etc/kvm /tmp/ui/logrus
cp tests/ui/kvm_ui.toml /etc/kvm/
cp server/service/ui/*.go tests/ui/client_test.go /tmp/ui/
cd /tmp/ui
# ほかのパッケージに頼るファイルと、公式のテストは除く
rm -f streamer.go displaypolicy_test.go screenoff_test.go
cat >logrus/logrus.go <<END
package logrus

import "log"

func Errorf(format string, args ...any) { log.Printf(format, args...) }
func Debugf(format string, args ...any) { log.Printf(format, args...) }
END
printf 'module github.com/sirupsen/logrus\n\ngo 1.25\n' >logrus/go.mod
cat >go.mod <<END
module ui

go 1.25

require github.com/sirupsen/logrus v0.0.0

replace github.com/sirupsen/logrus => ./logrus
END
qemu-aarch64 /src/target/aarch64-unknown-linux-gnu/release/nanokvm-ui &
trap 'kill $!' EXIT
go test -count=1 -v .
