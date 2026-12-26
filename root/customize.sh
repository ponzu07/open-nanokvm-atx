#!/bin/sh
# パッケージを入れ終えたルート($1)への仕上げ。土台のパッケージに入れられない、最初の1回だけのもの
set -eu
root=$1
cp -R --no-preserve=mode,ownership,timestamps "$(dirname "$0")/base/." "$root/"
ln -sf ../run/systemd/resolve/stub-resolv.conf "$root/etc/resolv.conf"
rm "$root/etc/.resolv.conf.systemd-resolved.bak"  # 作ったPCのDNSサーバー
rm "$root"/etc/ssh/ssh_host_*                     # 鍵は純正側のものを使う
rm "$root/etc/apt/apt.conf.d/99mmdebstrap"        # 古い一覧を受け入れる設定。作るときだけ要る
# 端末とsh -cは、純正と同じbashにする
chroot "$root" dpkg-divert --quiet --local --rename --add /usr/bin/sh
ln -s bash "$root/usr/bin/sh"
# Debianのpipは、Debianのモジュールを新しい版に替えられない。純正と同じように何でも入れられるように、
# /usr/localを利用者のPythonの環境にする。Debianのプログラムは、/usr/bin/python3を使うので変わらない
chroot "$root" python3 -m venv --system-site-packages /usr/local
# SSHとavahiは、純正で動いていれば、導入のときに有効にする。nginxは、PiKVMが自分の設定で動かす。
# e2scrubは、ここにはないLVMだけのもの
chroot "$root" systemctl --quiet disable ssh.service avahi-daemon.service nginx.service \
    e2scrub_reap.service e2scrub_all.timer
