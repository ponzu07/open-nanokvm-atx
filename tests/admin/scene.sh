#!/bin/sh
# 試験用のコンテナーの中で動く。1つのLANに、NanoKVMの代わりの機器を並べる。
set -eu

# machine 番号 ホスト名 MACアドレス サービスの名前 ポート
# 番号はIPアドレスの最後。avahiで名前とサービスを知らせ、ポートで待つ
machine() {
    space="m$1"
    network="--net=/run/netns/$space"
    ip netns add "$space"
    ip link add "$space" type veth peer name eth0 netns "$space" address "$3"
    ip link set "$space" master lan up
    nsenter "$network" ip address add "192.0.2.$1/24" dev eth0
    nsenter "$network" ip link set eth0 up
    start "$space" "$2" "$4" "$5" nsenter "$network"
}

# start 名前 ホスト名 サービスの名前 ポート 前に付けるコマンド...
start() {
    directory="/run/machine/$1"
    mkdir -p "$directory/services"
    printf '[server]\nhost-name=%s\nenable-dbus=no\n' "$2" >"$directory/avahi-daemon.conf"
    cat >"$directory/services/ssh.service" <<END
<?xml version="1.0"?>
<!DOCTYPE service-group SYSTEM "avahi-service.dtd">
<service-group>
  <name replace-wildcards="yes">$3</name>
  <service><type>_ssh._tcp</type><port>22</port></service>
</service-group>
END
    host="$2" port="$4"
    shift 4
    # avahiが使う場所を、機器ごとに分ける
    "$@" unshare --mount sh -c "
        mount --bind $directory /etc/avahi
        mount -t tmpfs none /run/avahi-daemon
        exec avahi-daemon --no-drop-root --no-chroot --no-rlimits --no-proc-title
    " >"$directory/avahi.log" 2>&1 &
    "$@" node /src/tests/admin/server.mjs "$host" "$port" >"$directory/server.log" 2>&1 &
}

ip link add lan address 02:00:5e:00:53:01 type bridge
ip address add 192.0.2.1/24 dev lan
ip link set lan up

start own kvm-0001 '%h SSH' 80
machine 10 kvm-1a2b 48:da:35:60:00:0a '%h SSH' 80
machine 11 rack 48:da:35:60:00:0b '%h' 80
# 無線でつないだNanoKVMは、ほかの会社のMACアドレスを持つ
machine 12 kvm-3c4d 02:00:5e:00:53:0c '%h SSH' 443
# NanoKVMではない機器
machine 20 nas 02:00:5e:00:53:14 '%h SSH' 80
wait
