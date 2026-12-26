#!/bin/sh
# 試験用のコンテナーの中で動く。本体にあるものを、同じ名前で用意してサーバーを動かす。
# 代わりのものの状態は/run/below/にあり、テストが読み書きする。
set -eu
cd /src

# リリースに入るもの
mkdir -p /usr/local/lib/systemd /usr/lib/nanokvm /etc/open-nanokvm-atx /kvmapp/scripts /kvmcomm/scripts /kvmcomm/edid
cp -a target/tests/web/server /kvmapp/
cp -a support/assistant /kvmapp/cua
# 映像用ソケットは試験用のプログラムが開くので、実機用のユニットはサーバーだけを入れる。
install -Dm644 systemd/system/nanokvm.service /usr/local/lib/systemd/system/nanokvm.service
cp server/make-certificate /usr/lib/nanokvm/
cp target/tests/web/libkvm.so /usr/lib/
echo 0.5.0 | tee /kvmapp/version >/etc/open-nanokvm-atx/version

# カーネルと、ほかの部品が作るもの
mkdir -p /run/below/lt6911_info /run/open-nanokvm-atx /run/kvm /etc/kvm /data
cp -a tests/web/below/. /
ln -s /kvmapp /dev/shm/
(
    cd /run/below/lt6911_info
    echo 'NanoKVM_Pro (ATX-B) 0123456789abcdef' >version
    echo stable >status
    echo 1280 >width
    echo 720 >height
    echo on | tee power hdmi_power >loopout_power
    ln -s edid edid_snapshot
)
echo 0123456789abcdef >/device_key
echo 1 >/run/below/boot_id
: >/run/open-nanokvm-atx/login
mkfifo /dev/hidg0 /dev/hidg1 /dev/hidg2
/kvmapp/scripts/usbdev.sh start

# 本体(192.0.2.1)とPC(192.0.2.2)を、1本のケーブルでつなぐ。PCは、インターネットの代わりもする。
# PCにIPv6のアドレスが遅れて付くと、ブラウザーがその時の接続を全部切るので、付けない
ip netns add pc
ip link add eth0 type veth peer name eth0 netns pc
ip address add 192.0.2.1/24 dev eth0
ip link set eth0 up
ip route add default via 192.0.2.2
nsenter --net=/run/netns/pc sh -eu <<END
ip address add 192.0.2.2/24 dev eth0
ip link set lo up
ip link set eth0 addrgenmode none
ip link set eth0 up
ip route add default via 192.0.2.1
END
echo '192.0.2.2 github.com pkgs.tailscale.com' >>/etc/hosts
openssl req -x509 -newkey rsa:2048 -nodes -subj /CN=internet \
    -addext subjectAltName=DNS:github.com,DNS:pkgs.tailscale.com,IP:192.0.2.2 \
    -keyout /run/below/internet.key -out /run/below/internet.crt 2>/dev/null
cat /run/below/internet.crt >>/etc/ssl/certs/ca-certificates.crt

systemctl daemon-reload
systemd-run -q --unit=below node /src/tests/web/below.mjs
systemd-run -q --unit=serial socat pty,link=/dev/ttyS1,rawer exec:cat
# 時計は変えずに、PCの時計に合わせたことにする
systemd-run -q --unit=clock chronyd -x -d 'server 192.0.2.2 iburst' 'bindcmdaddress /run/chrony/chronyd.sock'
systemd-run -q --unit=internet-clock nsenter --net=/run/netns/pc \
    chronyd -x -d 'local stratum 3' allow 'cmdport 0' 'bindcmdaddress /' 'pidfile /run/internet-clock.pid'
systemctl start nanokvm.service
until curl -sko /dev/null https://192.0.2.1/; do sleep 0.1; done
