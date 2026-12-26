"""基板の試験。使い方はrun.shにある。場面ごとに、導入したばかりのディスクから始める。"""

import random
import socket
import struct
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path

from board import (BOOT, FIXED, PASSWORD, ROOTFS, SPARE, STAGE, WORK, Board, debugfs, make_disk, put,
                   put_boot, run)

SCENES = {}
ROOT = '/open-nanokvm-atx/root'
PROGRAM = f'{ROOT}/var/lib/open-nanokvm-atx/releases/{(STAGE / "version").read_text().strip()}/bin/open-nanokvm-atx'
UNITS = '''boot.mount etc-kvm.mount root.mount var-lib-tailscale.mount nanokvm-settings.service nanokvm-settings-watch.service
    nanokvm-network.service open-nanokvm-atx-guard.service systemd-networkd.service systemd-resolved.service chrony.service
    ssh.service nanokvm-ui.service nanokvm-reset.path'''.split()
STATE = 'systemctl is-system-running --wait; systemctl --failed --no-legend --plain'
INSTALL = '(dpkg --configure -a && dpkg -i /run/open-nanokvm-atx/release/base.deb) > /tmp/log 2>&1 || cat /tmp/log'
# 純正と同じ設定になっていれば、何も出ない
DIFFERENCE = '''cmp /etc/hostname /stock/etc/hostname
    diff <(readlink /etc/localtime) <(readlink /stock/etc/localtime)
    diff <(grep ^root: /etc/shadow | cut -d: -f1-3) <(grep ^root: /stock/etc/shadow | cut -d: -f1-3)'''


def scene(function):
    SCENES[function.__name__.replace('_', '-')] = function
    return function


def expect(what, actual, expected):
    assert actual == expected, f'{what}: {expected!r}のはずが{actual!r}'


def expect_line(text, words):
    assert any(words in line for line in text.splitlines()), f'{words!r}がない:\n{text}'


@scene
def start(disk):
    """起動して、すべてのユニットが動く。もう一度起動しても同じ。"""
    machine, clock = None, 0
    for turn in 1, 2:
        with Board(disk, f'start-{turn}') as board:
            board.wait_login()
            expect('状態', board.ssh(STATE), 'running')
            units = UNITS + ['release.service'] * (turn - 1)
            expect('ユニット', board.ssh(f'systemctl is-active {" ".join(units)}').split(), ['active'] * len(units))
            writable = board.ssh('for path in / /boot /etc/kvm /root /var/lib/tailscale /stock; do test -w $path && echo $path; done')
            expect('書けるもの', writable.split(), ['/', '/boot', '/etc/kvm', '/root', '/var/lib/tailscale'])
            expect('AIアシスタントの設定', board.ssh('stat -c "%a %U" /etc/kvm/cua_cfg.json'), '600 root')
            expect('純正の値', board.ssh('hostname; date +%Z; cat /device_key'), 'kvm-test\nJST\n0123456789abcdef')
            expect('/rootの使い方', board.ssh('findmnt -no VFS-OPTIONS /root'), 'rw,noatime')
            expect('/stockのsetuidで得る権限', board.ssh("""install -m 4755 /usr/bin/id /etc/kvm/id
                runuser -u nobody -- /stock/etc/kvm/id -un; rm /etc/kvm/id"""), 'nobody')
            assert board.accepts(PASSWORD) and not board.accepts('wrong'), '純正のパスワードで入れない'
            expect('SSHの鍵', board.ssh("""ssh-keyscan -q -t ed25519 127.0.0.1 | cut -d' ' -f2- |
                diff - <(cut -d' ' -f1,2 /stock/etc/ssh/ssh_host_ed25519_key.pub)"""), '')
            expect('ウォッチドッグ', board.ssh('systemctl show -P WatchdogDevice -P RuntimeWatchdogUSec'),
                   '/dev/watchdog0\n30s')
            now = board.ssh('cat /etc/machine-id')
            assert len(now) == 32 and now == (machine or now), f'machine-idが変わった: {machine} {now}'
            machine = now
            now = int(board.ssh('date +%s'))
            assert now > clock, '時計が、前の起動より戻った'
            clock = now
            expect('ログの残る起動', board.ssh('journalctl --list-boots -q --no-pager | wc -l'), str(turn))
            # リリースに入れたユニットは、次の起動から動く
            board.ssh("""cd /run/open-nanokvm-atx/release; mkdir -p systemd/system/multi-user.target.wants; cd systemd/system
                printf '[Service]\\nType=oneshot\\nRemainAfterExit=yes\\nExecStart=true\\n' > release.service
                ln -s ../release.service multi-user.target.wants/""")
            board.restart()


@scene
def settings(disk):
    """分け合う設定は、どちらで変えても、もう一方に届く。"""
    with Board(disk, 'settings-1') as board:
        board.wait_login()
        expect('違い', board.ssh(DIFFERENCE), '')
        others = board.ssh('tail -n +2 /stock/etc/shadow; stat -c "%a %U" /stock/etc/shadow')
        board.ssh("""echo root:new-password | chpasswd; timedatectl set-timezone Asia/Kathmandu
            for directory in /etc/kvm /root /var/lib/tailscale; do echo hello > $directory/file; done; sleep 1""")
        expect('違い', board.ssh(DIFFERENCE), '')
        assert board.accepts('new-password') and not board.accepts(PASSWORD), '変えたパスワードで入れない'
        expect('純正の時間帯', board.ssh('readlink /stock/etc/localtime'), '../usr/share/zoneinfo/Asia/Kathmandu')
        expect('ほかの利用者', board.ssh('tail -n +2 /stock/etc/shadow; stat -c "%a %U" /stock/etc/shadow'), others)
        expect('ファイル', board.ssh('cat /stock/etc/kvm/file /stock/root/file /stock/var/lib/tailscale/file').split(),
               ['hello'] * 3)
        expect_line(board.ssh('touch /stock/file'), 'Read-only file system')
        board.ssh('rm /etc/localtime; ln -s /usr/share/zoneinfo/Asia/Dhaka /etc/localtime; sleep 1')
        expect('作り直したリンク', board.ssh('readlink /stock/etc/localtime'), '/usr/share/zoneinfo/Asia/Dhaka')
        # 変えた直後の再起動。改行がないのは、サーバーの書き方と同じ
        board.restart('printf renamed > /etc/hostname; systemctl reboot')
    with Board(disk, 'settings-2') as board:
        board.wait_login()
        expect('ホスト名', board.ssh('hostname; cat /stock/etc/hostname'), 'renamed\nrenamed')
        expect('違い', board.ssh(DIFFERENCE), '')
        board.restart()
    # 純正で変わったことにする。Japanは、古い名前の時間帯。初期化では、/etc/kvmも消える
    debugfs(disk, 'rm /etc/localtime', 'symlink /etc/localtime /usr/share/zoneinfo/Japan', 'rm /etc/hostname',
            'rm /etc/shadow', 'unlink /etc/kvm')
    put(disk, '/etc/hostname', 'from-stock\n')
    put(disk, '/etc/shadow', 'root:$6$x$y:20900:0:99999:7:::\n', '0100640')
    with Board(disk, 'settings-3') as board:
        board.wait_login()
        expect('状態', board.ssh(STATE), 'running')
        expect('純正の値', board.ssh('hostname; date +%Z; stat -c %a /etc/kvm'), 'from-stock\nJST\n755')
        expect('違い', board.ssh(DIFFERENCE), '')


@scene
def addresses(disk):
    """固定アドレスの一覧から、LANで空いている最初のものを選ぶ。"""
    # サーバーは、ファイルを書いたあと、リンクを切ってつなぐ
    cycle = "; systemd-run -q sh -c 'sleep 1; ip link set eth0 down; ip link set eth0 up'"
    look = "ip -4 -o address show dev eth0 | awk '{print $4}'; ip route show default | cut -d' ' -f3; resolvectl dns eth0 | cut -d' ' -f4"
    # 最初の読み直しだけが失敗しても、やり直して、つながる
    put(disk, f'{ROOT}/usr/local/sbin/networkctl', """#!/bin/sh
[ "$1" != reload ] || [ -e /run/failed ] || { touch /run/failed; exit 1; }
exec /usr/bin/networkctl "$@"
""", '0100755')
    with Board(disk, 'addresses') as board:
        board.wait_login()
        expect_line(board.ssh('journalctl -b -u nanokvm-network -o cat --no-pager'), 'networkctl reload: exit status: 1')
        # 10.0.2.3は、ほかの機器が使っている
        board.ssh(r"printf '# comment\r\n10.0.2.3/24\r\n10.0.2.77/24 10.0.2.2\r\n' > /boot/eth.nodhcp" + cycle)
        board.wait_login(FIXED)
        expect('一覧の2つ目', board.ssh(look, FIXED).split(), ['10.0.2.77/24', '10.0.2.2', '10.0.2.2'])
        board.link('cable', False)
        time.sleep(5)
        board.link('cable', True)
        time.sleep(10)
        expect('挿し直したケーブル', board.ssh(look, FIXED).split(), ['10.0.2.77/24', '10.0.2.2', '10.0.2.2'])
        board.ssh("echo '10.0.2.77/24 172.16.0.1' > /boot/eth.nodhcp" + cycle, FIXED)
        time.sleep(15)
        expect('届かないゲートウェイ', board.ssh(look, FIXED).split()[0], '10.0.2.77/24')
        board.ssh("echo '10.0.2.3/24' > /boot/eth.nodhcp" + cycle, FIXED)
        board.wait_login()
        expect('空きがなければDHCP', board.ssh(look).split(), ['10.0.2.15/24', '10.0.2.2', '10.0.2.3'])
        board.ssh('rm /boot/eth.nodhcp; systemctl kill -s KILL nanokvm-network')
        time.sleep(10)
        expect('落ちても、また動く', board.ssh(f'systemctl is-active nanokvm-network; {look}').split(),
               ['active', '10.0.2.15/24', '10.0.2.2', '10.0.2.3'])


@scene
def no_router(disk):
    """固定アドレスが使えず、DHCPサーバーもない間だけ、決まったアドレスを足す。"""
    put_boot(disk, 'eth.nodhcp', 'garbage\n')
    put(disk, f'{ROOT}/etc/systemd/system/watch.service', '[Service]\nExecStart=ip -4 -o monitor address\n')
    debugfs(disk, f'symlink {ROOT}/etc/systemd/system/multi-user.target.wants/watch.service ../watch.service')
    with Board(disk, 'no-router', lan=False) as board:
        time.sleep(100)
        board.link('lan', True)
        board.wait_login()
        seen = board.ssh('sleep 3; journalctl -u watch -o cat --no-pager')
        expect_line(seen, 'eth0    inet 192.168.90.1/22')
        expect_line(seen, 'Deleted')
        expect('受け取ったあと', board.ssh("ip -4 -o address show dev eth0 | awk '{print $4}'"), '10.0.2.15/24')


@scene
def broken_settings(disk):
    """純正側の設定が壊れていても、起動して、つながる。"""
    debugfs(disk, 'rm /etc/shadow', 'rm /etc/localtime', 'rm /etc/hostname')
    put(disk, '/etc/shadow', 'broken\n', '0100640')
    put(disk, '/etc/hostname', 'x' * 100)
    with Board(disk, 'broken-settings') as board:
        board.wait_login()
        expect('状態', board.ssh(STATE), 'running')
        print(board.ssh('hostname; journalctl -b -u nanokvm-settings -o cat --no-pager'))


@scene
def broken_boot_partition(disk):
    """/bootが壊れていても、起動して、つながる。"""
    with open(disk, 'r+b') as file:
        file.seek(BOOT)
        file.write(b'\xff' * (1 << 20))
    with Board(disk, 'broken-boot-partition') as board:
        board.wait_login()
        expect('失敗したユニット', board.ssh('systemctl is-system-running --wait; systemctl --failed --no-legend --plain | cut -d" " -f1'),
               'degraded\nboot.mount')


def resets(disk, name, words):
    with Board(disk, name) as board:
        expect_line(board.wait_reset(), words)


@scene
def no_release(disk):
    """このカーネルのリリースがなければ、理由を残して再起動する。"""
    debugfs(disk, f'unlink {PROGRAM.removesuffix("/bin/open-nanokvm-atx")}')
    resets(disk, 'no-release', 'init: /var/lib/open-nanokvm-atx/releases/')


@scene
def no_root(disk):
    """Debianのルートがなければ、理由を残して再起動する。"""
    debugfs(disk, f'unlink {ROOT}')
    resets(disk, 'no-root', 'init: /disk/open-nanokvm-atx/root: No such file or directory')


@scene
def guard_fails(disk):
    """リリースを見張るプログラムが動かなければ、再起動する。"""
    debugfs(disk, f'rm {PROGRAM}')
    put(disk, PROGRAM, '#!/bin/sh\nexit 1\n', '0100755')
    resets(disk, 'guard-fails', 'reboot: Restarting system')


@scene
def no_settings(disk):
    """/etc/kvmを分け合えなければ、だれでもパスワードを決められる状態で動かさずに、再起動する。"""
    debugfs(disk, 'rm /etc/kvm/menubar', 'rmdir /etc/kvm')
    put(disk, '/etc/kvm', '')
    resets(disk, 'no-settings', 'etc-kvm.mount')


@scene
def stuck(disk):
    """起動の途中で止まったら、再起動する。10分は、試験では60秒に縮める。"""
    units = f'{ROOT}/etc/systemd/system'
    debugfs(disk, f'mkdir {units}/basic.target.d')
    put(disk, f'{units}/basic.target.d/quick.conf', '[Unit]\nJobTimeoutSec=60s\n')
    put(disk, f'{units}/stuck.service',
        '[Unit]\nDefaultDependencies=no\nBefore=sysinit.target\n[Service]\nType=oneshot\nExecStart=sleep infinity\n')
    debugfs(disk, f'symlink {units}/sysinit.target.wants/stuck.service ../stuck.service')
    resets(disk, 'stuck', 'reboot: Restarting system')


@scene
def frozen(disk):
    """systemdが落ちたら、ウォッチドッグが再起動する。"""
    with Board(disk, 'frozen') as board:
        board.wait_login()
        expect_line(board.restart('kill -SEGV 1'), 'fakesoc: the watchdog resets the board')


@scene
def damaged(disk):
    """壊れたファイルシステムは、起動のときに直して再起動する。そのあとは、普通に起動する。"""
    # 名前のないファイルを残し、壊れているという印を付ける
    debugfs(disk, 'unlink /etc/kvm/menubar', 'set_super_value state 2')
    with Board(disk, 'damaged-1') as board:
        board.wait_reset()
    run('e2fsck', '-fn', f'{disk}?offset={ROOTFS}', capture_output=True)
    with Board(disk, 'damaged-2') as board:
        board.wait_login()
        expect('状態', board.ssh(STATE), 'running')


@scene
def full_disk(disk):
    """イメージでeMMCが一杯になっても、設定は壊れずに起動し、消せば元どおりに使える。"""
    with Board(disk, 'full-disk-1') as board:
        board.wait_login()
        board.ssh('fallocate -l 4G /data/big.iso; cat /dev/zero > /data/rest.iso')
        expect_line(board.ssh('echo root:new-password | chpasswd'), 'password not changed')
        board.restart()
    with Board(disk, 'full-disk-2') as board:
        board.wait_login()
        expect('状態', board.ssh(STATE), 'running')
        assert board.accepts(PASSWORD), '前のパスワードで入れない'
        # systemdは、空きがちょうど1ブロックだと、/var/tmpを使うサービスを起動できない
        expect('空きが1ブロックのとき', board.ssh("""systemctl stop chrony systemd-logind; rm /data/rest.iso
            head -c 4096 /dev/urandom > /data/block; cat /dev/zero > /data/rest.iso 2> /dev/null; sync; rm /data/block; sync
            systemctl start chrony systemd-logind; systemctl is-active chrony systemd-logind"""), 'active\nactive')
        board.ssh('rm /data/*.iso; echo root:new-password | chpasswd; sleep 1')
        assert board.accepts('new-password'), '変えたパスワードで入れない'
        expect('違い', board.ssh(DIFFERENCE), '')


@scene
def power_cuts(disk):
    """設定を変え、パッケージを入れている間に電源を切っても、起動して、設定は純正と同じになる。"""
    chance = random.Random(1)
    for cuts in range(6):
        with Board(disk, f'power-cuts-{cuts}') as board:
            board.wait_login()
            expect('状態', board.ssh(STATE), 'running')
            expect('違い', board.ssh(DIFFERENCE), '')
            name = board.ssh('hostname')
            assert cuts == 0 or name.startswith(f'kvm{cuts - 1}-'), f'電源を切る6秒より前の変更が消えた: {name}'
            expect('ファイルシステム', board.ssh('journalctl -b -k -o cat --no-pager | grep -i "ext4-fs error"'), '')
            expect('途中で切れたパッケージの入れ直し', board.ssh(f'{INSTALL}; dpkg --audit; dpkg --verify open-nanokvm-atx'), '')
            board.ssh(f"""echo kvm{cuts}-0 > /etc/hostname; sleep 6
                systemd-run -q sh -c 'while :; do dpkg -i /run/open-nanokvm-atx/release/base.deb; done'
                systemd-run -q bash -c 'while :; do for zone in Asia/Tokyo Europe/Paris; do
                    timedatectl set-timezone $zone; echo root:$RANDOM | chpasswd; echo kvm{cuts}-$RANDOM > /etc/hostname; done; done'""")
            time.sleep(chance.uniform(1, 8))


# 利用者の設定。どのファイルにも同じ言葉を入れておき、戻したあとに探す
WORD = 'set-by-the-user'
SETTINGS = '''leave() { for file; do mkdir -p "$(dirname "$file")"; echo "# set-by-the-user" >> "$file"; done; }
    mount -o remount,bind,rw /stock
    for root in "" /stock; do
        leave $root/usr/bin/tailscale $root/usr/sbin/tailscaled $root/etc/default/tailscaled $root/var/cache/tailscale/x \\
            $root/etc/kvmadmin/x $root/kvmadmin/x $root/userapp/x
        mkdir -p $root/etc/systemd/system/multi-user.target.wants $root/etc/systemd/system/sockets.target.wants
        cd $root/etc/systemd/system; leave tailscaled.service kvmadmin.service
        ln -s ../tailscaled.service ../kvmadmin.service multi-user.target.wants
        ln -sf /lib/systemd/system/ssh.service multi-user.target.wants
        ln -sf /lib/systemd/system/ssh.service sshd.service
        ln -sf /lib/systemd/system/ssh.socket sockets.target.wants
    done
    mkdir -p /stock/etc/kvmd; cd /stock/etc/kvmd; leave htpasswd ipmipasswd vncpasswd vncpasswds/admin totp.secret
    chown 7:7 *; chmod 600 *
    mount -o remount,bind,ro /stock
    leave /etc/kvm/pwd /etc/kvm/scripts/x /root/.tailscale/x /etc/kvmd/override.yaml /etc/open-nanokvm-atx/server.txt \\
        /etc/open-nanokvm-atx/signers /root/kept
    cd /boot; leave .server.txt disk.inquiry_string force_fps hostname rndis uac2.function_name usb.disk0
    # Tailscaleは、止まるときに鍵を書き直す
    printf "[Service]\\nExecStart=sleep infinity\\nExecStopPost=sh -c 'echo set-by-the-user > /var/lib/tailscale/state'\\n" \\
        >> /etc/systemd/system/tailscaled.service
    systemctl daemon-reload; systemctl start tailscaled
    cat /kvmcomm/edid/nanokvm-pro-1920x1080-60.bin > /proc/lt6911_info/edid
    timedatectl set-timezone Asia/Kathmandu; hostnamectl hostname renamed; echo root:changed | chpasswd; sleep 1'''
# 設定のある場所の、すべてのファイルと、書き換えた時刻
FILES = r"""find /boot /data /etc /root /stock /usr/bin /usr/sbin /var/cache /var/lib/tailscale \
    -path /stock/open-nanokvm-atx -prune -o -printf '%p %s %T@ %l\n' | sort"""
RESET = '/usr/lib/nanokvm/nanokvm-host reset'
# nanokvm-reset.serviceと同じで、/stockに書けるのは、このサービスだけ
SERVICE = 'systemd-run -q -p PrivateMounts=yes --unit=factory-reset'
SSH_LINKS = 'for root in "" /stock; do cd $root/etc/systemd/system; ls -d sshd.service *.wants/ssh.* 2> /dev/null; done'
# WORDが残ったファイル
LEFT = f"""for root in / /stock; do
    cd $root; grep -rls {WORD} boot etc kvmadmin root userapp usr/bin usr/sbin var/cache var/lib/tailscale; done"""


def add_spare(disk):
    """SSHが切れても中を見られるように、別の番号で待つsshdを足す。"""
    units = f'{ROOT}/etc/systemd/system'
    put(disk, f'{units}/spare.service', '[Service]\nRuntimeDirectory=sshd\nExecStart=/usr/sbin/sshd -D -p 2222\n')
    debugfs(disk, f'symlink {units}/multi-user.target.wants/spare.service ../spare.service')


def expect_defaults(board):
    """どこも、工場出荷時の設定になっている。"""
    expect('残ったファイル', board.ssh(f'{LEFT}; ls /stock/data', SPARE).split(), ['root/kept', 'root/kept', 'stock.iso'])
    expect('SSH', board.ssh(f'{SSH_LINKS}; systemctl is-active ssh.service ssh.socket; ss -Hltn "sport = :22"', SPARE),
           'inactive\ninactive')
    assert board.accepts('sipeed', SPARE) and not board.accepts('changed', SPARE), '初めのパスワードで入れない'
    expect('初めの設定', board.ssh('hostname; readlink /etc/localtime; ls /etc/open-nanokvm-atx; ls -A /boot', SPARE).split(),
           ['kvm-0001', '/usr/share/zoneinfo/Asia/Shanghai', 'version', 'usb.ncm', 'ver'])
    expect('違い', board.ssh(DIFFERENCE, SPARE), '')
    pikvm = 'cd /stock/etc/kvmd; cat htpasswd ipmipasswd vncpasswd vncpasswds/admin totp.secret; stat -c "%a %u" * | uniq'
    expect('純正のPiKVM', board.ssh(pikvm, SPARE), 'admin:admin\nadmin:admin\nadmin\nadmin\n600 7')


@scene
def factory_reset(disk):
    """工場出荷時に戻すと、両方のシステムから利用者の設定が消え、SSHが切れる。途中で電源が切れたら、やり直せる。"""
    add_spare(disk)
    with Board(disk, 'factory-reset-1') as board:
        board.wait_login(SPARE)
        expect('設定の準備', board.ssh(SETTINGS, SPARE), '')
        expect_line(board.ssh(f'{FILES} > /run/files; {RESET} --dry-run', SPARE), 'systemctl reboot')
        expect('--dry-runが変えたもの', board.ssh(f'{FILES} | diff /run/files -; systemctl is-active tailscaled', SPARE), 'active')
        board.ssh('sync', SPARE)
    for cut, seconds in enumerate((0.5, 1, 1.5, 2, 3)):
        with Board(disk, f'factory-reset-cut-{cut}') as board:
            board.wait_login(SPARE)
            if board.accepts('sipeed', SPARE):
                expect('公開されているパスワードで入れるときのSSH', board.ssh(SSH_LINKS, SPARE), '')
            board.ssh(f'{SERVICE} {RESET}', SPARE)
            time.sleep(seconds)
    with Board(disk, 'factory-reset-2') as board:
        board.wait_login(SPARE)
        board.ssh(f'{SERVICE} {RESET}', SPARE)
        board.wait_reset()
    with Board(disk, 'factory-reset-3') as board:
        board.wait_login(SPARE)
        expect('状態', board.ssh(STATE, SPARE), 'running')
        steps = board.ssh('journalctl -u factory-reset -o cat --no-pager', SPARE)
        expect_line(steps, 'EDID')
        assert 'error' not in steps, steps
        expect_defaults(board)
        board.ssh('systemctl enable -q --now ssh.service', SPARE)
        board.wait_login()


@scene
def reset_fails(disk):
    """1つが消せなくても、残りは工場出荷時に戻す。再起動せずに失敗し、原因がなくなってから行えば、戻しきる。"""
    add_spare(disk)
    with Board(disk, 'reset-fails-1') as board:
        board.wait_login(SPARE)
        expect('設定の準備', board.ssh(f'{SETTINGS}; mount -o remount,ro /boot', SPARE), '')
        # /run/sshdは、ssh.serviceが止まると消える。ないと、別の番号でも入れない
        steps = board.ssh(f'{SERVICE} --wait {RESET}; mkdir -p /run/sshd; journalctl -u factory-reset -o cat --no-pager', SPARE)
        expect_line(steps, '/boot/.server.txtを消す: Read-only file system')
        expect_line(steps, '戻せなかったものがある')
        kept = ['.server.txt', 'disk.inquiry_string', 'force_fps', 'hostname', 'rndis', 'uac2.function_name', 'usb.disk0']
        expect('残ったファイル', sorted(board.ssh(LEFT, SPARE).split()),
               [f'boot/{name}' for name in kept] + ['root/kept', 'root/kept'])
        expect('SSH', board.ssh(f'{SSH_LINKS}; systemctl is-active ssh.service', SPARE), 'inactive')
        assert board.accepts('sipeed', SPARE), '初めのパスワードで入れない'
        expect('違い', board.ssh(DIFFERENCE, SPARE), '')
        expect_line(board.ssh('touch /stock/file', SPARE), 'Read-only file system')
        board.ssh(f'mount -o remount,rw /boot; systemctl reset-failed; {SERVICE} {RESET}', SPARE)
        board.wait_reset()
    with Board(disk, 'reset-fails-2') as board:
        board.wait_login(SPARE)
        expect_defaults(board)


@scene
def packages(disk):
    """公式のパッケージは入らず、土台のパッケージは、消せないが入れ直せる。"""
    with Board(disk, 'packages') as board:
        board.wait_login()
        for name in 'nanokvm', 'kvmcomm', 'pikvm':
            refused = board.ssh(f"""cd /tmp; mkdir -p {name}/DEBIAN {name}/kvmapp; echo official > {name}/kvmapp/official
                printf 'Package: {name}\\nVersion: 9\\nArchitecture: all\\nMaintainer: x\\nDescription: x\\n' > {name}/DEBIAN/control
                dpkg-deb -b {name} {name}.deb > /dev/null
                dpkg -i ./{name}.deb; apt-get install -y ./{name}.deb""")
            expect_line(refused, f'conflicting packages - not installing {name}')
            expect_line(refused, f'open-nanokvm-atx : Conflicts: {name}')
        expect_line(board.ssh('apt-get remove -y open-nanokvm-atx'), 'Essential packages were removed')
        expect_line(board.ssh('dpkg -r open-nanokvm-atx'), 'this is a protected package')
        expect('入れ直し', board.ssh(f'{INSTALL}; dpkg --audit; dpkg --verify open-nanokvm-atx; systemctl is-system-running'), 'running')


# 純正にあるものとDebianにあるものの、どちらも新しい版が要るモジュール
WHEELS = r'''import zipfile
for name, needs in {'stock': [], 'tqdm': [], 'newer': ['stock', 'tqdm']}.items():
    with zipfile.ZipFile(f'/tmp/{name}-99-py3-none-any.whl', 'w') as wheel:
        wheel.writestr(f'{name}.py', '__version__ = "99"')
        wheel.writestr(f'{name}-99.dist-info/METADATA', f'Metadata-Version: 2.1\nName: {name}\nVersion: 99\n'
                       + ''.join(f'Requires-Dist: {need}>=99\n' for need in needs))
        wheel.writestr(f'{name}-99.dist-info/WHEEL', 'Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n')
        wheel.writestr(f'{name}-99.dist-info/RECORD', '')
'''


@scene
def pip(disk):
    """pipで、Debianや純正にあるものより新しいモジュールを入れられる。Debianのプログラムが使うものは変わらない。"""
    with Board(disk, 'pip') as board:
        board.wait_login()
        expect('モジュールの準備', board.ssh(f"""mount -o remount,bind,rw /stock
            mkdir -p /stock/usr/local/lib/python3.13/site-packages/stock-1.dist-info
            cd /stock/usr/local/lib/python3.13/site-packages; echo '__version__ = "1"' > stock.py
            printf 'Metadata-Version: 2.1\\nName: stock\\nVersion: 1\\n' > stock-1.dist-info/METADATA
            mount -o remount,bind,ro /stock
            python3 - << 'EOF'\n{WHEELS}EOF"""), '')
        used = "-c 'import stock, tqdm; print(stock.__version__, tqdm.__version__)'"
        debian = board.ssh("dpkg-query -W -f '${Version}' python3-tqdm | sed 's/-.*//'")
        expect('入れる前', board.ssh(f'python {used}; /usr/bin/python3 {used}'), f'1 {debian}\n1 {debian}')
        expect_line(board.ssh('pip install --no-index --find-links /tmp newer'), 'Successfully installed newer-99 stock-99 tqdm-99')
        expect('入れたあと', board.ssh(f'python {used}; python3 {used}; /usr/bin/python3 {used}'), f'99 99\n99 99\n99 {debian}')


AHEAD = 10 * 86400  # 試験の時刻サーバーが進んでいる秒数


def answer_name(question):
    """DNS: どの名前にも、ルーターのアドレス(10.0.2.2)を答える。"""
    end = question.index(b'\0', 12) + 5
    is_ipv4 = question[end - 4:end - 2] == b'\0\1'
    answer = b'\xc0\x0c' + struct.pack('>HHIH', 1, 1, 60, 4) + bytes([10, 0, 2, 2]) if is_ipv4 else b''
    return question[:2] + struct.pack('>HHHHH', 0x8180, 1, is_ipv4, 0, 0) + question[12:end] + answer


def answer_time(question):
    """NTP: 本当の時刻より、AHEADだけ進んだ時刻を答える。"""
    now = struct.pack('>Q', int((time.time() + AHEAD + 2208988800) * 2**32))
    return struct.pack('>BBbb8x4s', 0x24, 1, 0, -20, b'TEST') + now + question[40:48] + now * 2


def serve(port, answer):
    """ルーターへの問い合わせに答える。qemuは、10.0.2.2に届いたものを、コンテナーの中の127.0.0.1に渡す。"""
    with socket.socket(type=socket.SOCK_DGRAM) as server:
        server.bind(('127.0.0.1', port))
        while True:
            question, client = server.recvfrom(512)
            server.sendto(answer(question), client)


@scene
def clock(disk):
    """DHCPで教わったDNSサーバーで名前を引き、時刻サーバーに時計を合わせる。"""
    # qemuは、10.0.2.3に届いた名前の問い合わせを、ここに書いたDNSサーバーに渡す
    Path('/etc/resolv.conf').write_text('nameserver 127.0.0.1\n')
    for port, answer in (53, answer_name), (123, answer_time):
        threading.Thread(target=serve, args=(port, answer), daemon=True).start()
    with Board(disk, 'clock') as board:
        board.wait_login()
        expect('名前', board.ssh('getent hosts deb.debian.org').split(), ['10.0.2.2', 'deb.debian.org'])
        now = board.ssh('chronyc waitsync 60 1 0 1 > /dev/null; date +%s')
        assert abs(time.time() + AHEAD - int(now)) < 10, f'時計が合わない: {now}'


@scene
def display(disk):
    """本体の画面とUSRボタン。短く押すと画面が消え、長く押して離すと、工場出荷時の設定に戻すプログラムが1回だけ動く。"""
    with Board(disk, 'display') as board:
        def picture():
            return board.ssh('curl -s 127.0.0.1:65501/api/ui/get')
        board.wait_login()
        expect_line(picture(), '"eth":true,"hdmi":true')
        # 戻すプログラムの代わり
        board.ssh(r"""printf '#!/bin/sh\necho "reset: $*" > /dev/kmsg; systemctl reboot\n' > /run/reset; chmod 755 /run/reset
            mount --bind /run/reset "$(realpath /usr/lib/nanokvm/nanokvm-host)" """)
        expect_line(picture(), '"sleep":false')
        board.press(0.3)
        time.sleep(2)
        expect_line(picture(), '"sleep":true')
        board.press(5)  # 秒読みの間に離すと、やめて、画面が点く
        time.sleep(5)
        expect_line(picture(), '"sleep":false')
        expect('エラー', board.ssh('journalctl -b _SYSTEMD_UNIT=nanokvm-ui.service -o cat --no-pager'), '')
        board.press(9)
        expect('戻した回数', board.wait_reset().count('reset: reset'), 1)


def main():
    names = sys.argv[1:] or list(SCENES)
    WORK.mkdir(parents=True, exist_ok=True)
    clean, disk = WORK / 'clean.img', WORK / 'disk.img'
    make_disk(clean)
    failed = False
    for name in names:
        print(f'== {name}: {SCENES[name].__doc__}', flush=True)
        run('cp', '--reflink=auto', '--sparse=always', clean, disk)
        started = time.monotonic()
        try:
            SCENES[name](disk)
            result = 'ok'
        except (AssertionError, subprocess.SubprocessError):
            traceback.print_exc()
            failed = True
            result = f'NG。シリアルの出力は{WORK}にある'
        print(f'== {name}: {result} ({time.monotonic() - started:.0f}秒)', flush=True)
    sys.exit(failed)


main()
