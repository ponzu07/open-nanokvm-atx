#!/bin/sh
# NanoKVM Adminを、本物のsystemdとavahiのあるコンテナーで動かし、ブラウザーで一通り使う。
# コンテナーは、どのネットワークにもつながない。画面の写真はtarget/shots/に残る。
set -eu
cd "$(dirname "$0")/../.."

if [ "${1-}" != inside ]; then
    ./build.sh admin
    podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src \
        -e CARGO_HOME=/src/target/cargo open-nanokvm-atx \
        cargo build --release --locked -p kvmadmin -j "${JOBS:-$(nproc)}"
    rm -rf target/shots
    mkdir target/shots
    image=$(podman build -q tests/admin)
    # プロセスの数を限ると、ブラウザーがときどき落ちる
    container=$(podman run -d --rm --systemd=always --network none --pids-limit -1 \
        --cap-add NET_ADMIN,SYS_ADMIN --security-opt label=disable \
        -v "$PWD:/src:ro" -v "$PWD/target/shots:/shots" "$image")
    trap 'podman rm -f -t 0 "$container" >/dev/null' EXIT
    # systemdより先に中に入ると、ユニットのメモリーの上限が効かなくなる
    until podman top "$container" comm | grep -q systemd-journal; do sleep 0.1; done
    podman exec "$container" sh /src/tests/admin/run.sh inside
    exit
fi

# 本体と同じ場所に置く
mkdir -p /usr/lib/nanokvm /usr/local/lib/systemd /etc/kvm
cp target/release/kvmadmin /usr/lib/nanokvm/
ln -s /src/target/stage/lib/kvmadmin-web /usr/lib/nanokvm/
cp -a systemd/. /usr/local/lib/systemd/
systemd-sysusers --inline 'u kvmadmin - "NanoKVM Admin"'
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -subj /CN=kvm \
    -keyout /etc/kvm/server.key -out /etc/kvm/server.crt 2>/dev/null
printf 'proto: https\n' >/etc/kvm/server.yaml
chmod 600 /etc/kvm/server.*
systemctl daemon-reload
# 公式のページで入れるまでは動かない
systemctl preset kvmadmin.service
[ "$(systemctl is-enabled kvmadmin.service)" = disabled ]

sh tests/admin/scene.sh >/run/scene.log 2>&1 &
systemctl enable --now kvmadmin.service
node tests/admin/walk.mjs
