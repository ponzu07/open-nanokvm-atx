"""本物のプログラムとパッケージで、導入から取り外しまでを試す。使い方はrun.shにある。"""

import http.server
import json
import random
import shutil
import ssl
import subprocess
import sys
import threading
import time

from unit import BASE, FIRST, MISSING, ROOT, SECOND, WORK, Unit, debugfs, make_disk, make_packages, make_stock, package, put, run

SCENES = {}
# 純正のシステムから見た、このリポジトリのシステム
OURS = '/open-nanokvm-atx/root'
PROGRAM = '/open-nanokvm-atx/open-nanokvm-atx'
LOG_IN = 'printf 1 > /run/open-nanokvm-atx/login; sleep 3'
TRY = f'/files/open-nanokvm-atx try --unsigned /files/{package(FIRST).name}'
# kvmdの代わり
KVMD = '''import http.server, socketserver
http.server.SimpleHTTPRequestHandler.log_message = lambda *_: None
socketserver.UnixStreamServer("/run/kvmd/kvmd.sock", http.server.SimpleHTTPRequestHandler).serve_forever()'''
# 見張りが、15分たったときの判断を終えるのを待つ
JUDGED = 'until systemctl show -P SubState open-nanokvm-atx-guard | grep -qx exited; do sleep 1; done'
# 純正のルートは、こちらでは/stockに見える
UPDATE = f'open-nanokvm-atx update /stock/files/{package(SECOND).name}'


def scene(function):
    SCENES[function.__name__.replace('_', '-')] = function
    return function


def expect(what, actual, expected):
    assert actual == expected, f'{what}: {expected!r}のはずが{actual!r}'


def expect_words(text, words):
    assert words in text, f'{words!r}がない:\n{text}'


def trust(unit):
    """試験用の鍵を、本体が受け入れるようにする。"""
    key = (WORK / 'key.pub').read_text().strip()
    unit.ssh(f"""echo 'release namespaces="open-nanokvm-atx" {key}' > /etc/open-nanokvm-atx/signers""")


def install(unit, command=f'{TRY} /files/root.tar.xz'):
    unit.ssh(command)
    expect('試すもの', unit.reset(), FIRST)
    trust(unit)
    unit.ssh(f'{LOG_IN}; open-nanokvm-atx install')
    expect('入れたもの', unit.reset(), FIRST)


@scene
def life(disk):
    """試し、入れ、更新し、戻し、純正と行き来し、取り除く。"""
    with Unit(disk, 'life') as unit:
        expect('はじめ', unit.running, 'stock')
        before = unit.boot_partitions()
        unit.ssh(f'{TRY} /files/root.tar.xz')
        expect('試すもの', unit.reset(), FIRST)
        expect('状態', unit.ssh('systemctl is-system-running --wait; systemctl --failed --no-legend --plain'), 'running')
        expect('status', unit.status(), {'running': FIRST, 'releases': [{'version': FIRST, 'confirmed': False}]})
        expect('土台のパッケージ', unit.ssh("dpkg-query -W -f '${Version}' open-nanokvm-atx; dpkg --audit"), str(BASE))
        expect('純正と分け合うもの', unit.ssh('hostname; cat /device_key'), 'kvm-test\n0123456789abcdef')
        trust(unit)
        expect_words(unit.ssh('open-nanokvm-atx install'), 'まだログインがない')
        unit.ssh(f'{LOG_IN}; open-nanokvm-atx install')
        expect('入れたもの', unit.reset(), FIRST)
        expect('電源を入れ直したあと', unit.power_on(), FIRST)

        unit.ssh(f'dpkg --purge {MISSING}; {UPDATE}')
        expect('更新したもの', unit.reset(), SECOND)
        expect('足りなかったパッケージ', unit.ssh(f"dpkg-query -W -f '${{Status}}' {MISSING}"), 'install ok installed')
        expect('土台のパッケージ', unit.ssh("dpkg-query -W -f '${Version}' open-nanokvm-atx; dpkg --audit"), str(BASE + 1))
        expect_words(unit.ssh(UPDATE), 'まだログインがない')
        unit.ssh('echo just before the crash > /dev/kmsg; kill -SEGV 1')
        expect('ログインの前に落ちたあと', unit.reset(), FIRST)
        expect_words(unit.ssh('open-nanokvm-atx log'), 'just before the crash')
        unit.ssh('open-nanokvm-atx back')
        expect('戻したもの', unit.reset(), SECOND)
        unit.ssh(LOG_IN)
        expect('status', unit.status(), {'running': SECOND, 'releases': [
            {'version': FIRST, 'confirmed': True}, {'version': SECOND, 'confirmed': True}]})
        unit.ssh('systemctl reboot')
        expect('普通に再起動したあと', unit.reset(), SECOND)

        expect_words(unit.ssh('open-nanokvm-atx stock'), f'{PROGRAM} install')
        expect('純正', unit.reset(), 'stock')
        expect_words(unit.ssh(f'{PROGRAM} log'), 'reboot: Restarting system')
        unit.ssh(f'{PROGRAM} install')
        expect('純正から戻ったあと', unit.reset(), SECOND)
        unit.ssh('open-nanokvm-atx stock')
        expect('純正', unit.reset(), 'stock')
        # 純正の側に置いてあるのは、最初に試したときのもの。代わりに、新しいリリースのものが動く
        newer = f'{OURS}/var/lib/open-nanokvm-atx/releases/{SECOND}/bin/open-nanokvm-atx'
        expect('新しいプログラム', unit.ssh(f"""mv {newer} /newer; printf '#!/bin/sh\necho newer "$@"' > {newer}
            chmod +x {newer}; {PROGRAM} remove --keep-files; mv /newer {newer}"""), 'newer remove --keep-files')
        unit.ssh(f'{PROGRAM} update /files/{package(FIRST).name}')
        expect('純正から更新したもの', unit.reset(), FIRST)
        unit.ssh('open-nanokvm-atx stock')
        expect('純正', unit.reset(), 'stock')
        expect_words(unit.ssh(f'{PROGRAM} remove'), '取り除いた')
        expect('残ったファイル', unit.ssh('ls -d /open-nanokvm-atx 2> /dev/null'), '')
        assert unit.boot_partitions() == before, '起動に使う区画が、はじめと違う'
        expect('取り除いたあと', unit.power_on(), 'stock')


@scene
def limit(disk):
    """15分たったときの見張り。起動してからの時間は、試験が決める。"""
    with Unit(disk, 'limit') as unit:
        unit.ssh(f'{TRY} /files/root.tar.xz')
        unit.board.wait_reset()
        guard = f'{OURS}/etc/systemd/system/open-nanokvm-atx-guard.service.d'
        debugfs(disk, f'mkdir {guard}')
        put(disk, f'{guard}/uptime.conf', '[Service]\nBindReadOnlyPaths=/etc/uptime:/proc/uptime\n')
        put(disk, f'{OURS}/etc/uptime', '1.00 1.00\n')
        expect('試すもの', unit.reset(), FIRST)
        unit.ssh('echo 900.00 1.00 > /etc/uptime')
        expect('ログインがなかったあと', unit.reset(), 'stock')

        install(unit, f'echo 1.00 1.00 > {OURS}/etc/uptime; {TRY}')
        # PiKVMのモード。80番で応答するのは、中継するだけのnginx
        unit.ssh(f"""echo pikvm > /etc/open-nanokvm-atx/server.txt; echo '{KVMD}' > /etc/kvmd.py
            (echo [Service]; echo RuntimeDirectory=kvmd; echo ExecStart=python3 /etc/kvmd.py
            echo [Install]; echo WantedBy=multi-user.target) > /etc/systemd/system/kvmd.service
            systemctl enable --now kvmd; echo 900.00 1.00 > /etc/uptime; {JUDGED}; kill -SEGV 1""")
        expect('使えると分かってから落ちたあと', unit.reset(), FIRST)
        unit.ssh(f'{JUDGED}; echo 1.00 1.00 > /etc/uptime; systemctl disable --now kvmd; systemctl reboot')
        expect('普通に再起動したあと', unit.reset(), FIRST)
        unit.ssh('echo 900.00 1.00 > /etc/uptime')
        expect('kvmdが応答しなかったあと', unit.reset(), 'stock')


@scene
def power_cuts(disk):
    """どこで電源を切っても、決まったものが起動し、やり直せば終わる。"""
    chance = random.Random(1)

    def cut(command, seconds):
        unit.ssh(f"systemd-run -q {command}")
        time.sleep(chance.uniform(0, seconds))
        return unit.power_on()

    with Unit(disk, 'power-cuts') as unit:
        before = unit.boot_partitions()
        for _ in range(4):
            expect('試す途中で切ったあと', cut(f'{TRY} /files/root.tar.xz', 100), 'stock')
        install(unit)
        for _ in range(4):
            expect('更新の途中で切ったあと', cut(UPDATE, 25), FIRST)
        for _ in range(4):
            # 土台のパッケージを古いことにして、dpkgが入れ直している間を狙う
            unit.ssh(f"""sed -i '/^Package: open-nanokvm-atx$/,/^$/s/^Version: .*/Version: 1/' /var/lib/dpkg/status; sync
                systemd-run -q {UPDATE}; until pgrep -f -- --install; do sleep 0.02; done; sleep {chance.uniform(0, 4)}""")
            expect('dpkgの途中で切ったあと', unit.power_on(), FIRST)
        unit.ssh(UPDATE)
        expect('更新したもの', unit.reset(), SECOND)
        expect('壊れたパッケージ', unit.ssh('dpkg --audit; dpkg --verify open-nanokvm-atx; apt-get check > /dev/null'), '')
        for _ in range(4):
            if unit.running != 'stock':
                unit.ssh('open-nanokvm-atx stock')
                expect('純正', unit.reset(), 'stock')
            cut(f'{PROGRAM} remove', 10)
        # 消している途中で切れると、プログラムもない
        expect_words(unit.ssh('/files/open-nanokvm-atx remove'), '取り除いた')
        expect('残ったファイル', unit.ssh('ls -d /open-nanokvm-atx 2> /dev/null'), '')
        assert unit.boot_partitions() == before, '起動に使う区画が、はじめと違う'


@scene
def two_users(disk):
    """おかしなものは断る。ページと端末から同時に更新すると、1つだけが入る。"""
    with Unit(disk, 'two-users') as unit:
        install(unit)
        name = f'/stock/files/{package(SECOND).name}'
        for words, command in (
                ('署名が正しくない', f'head -c 1000000 {name} > /tmp/x; tail -c 400 {name} >> /tmp/x; open-nanokvm-atx update /tmp/x'),
                ('署名がない', 'open-nanokvm-atx update /dev/null'),
                ('No such file', 'open-nanokvm-atx inspect /nothing'),
                ('いま動いている', f'open-nanokvm-atx update /stock/files/{package(FIRST).name}'),
                ('純正のシステムで動かす', f'open-nanokvm-atx try {name}'),
                ('純正のシステムで動かす', 'open-nanokvm-atx remove'),
                ('使い方', 'open-nanokvm-atx update --force')):
            answer = unit.ssh(f'{command}; echo exit $?')
            expect_words(answer, words)
            expect_words(answer, 'exit 1')
        expect('inspect', json.loads(unit.ssh(f'open-nanokvm-atx inspect {name}'))['version'], SECOND)

        both = unit.ssh(f'''for user in 1 2; do (open-nanokvm-atx update --no-restart {name}; echo exit $?) > /tmp/$user 2>&1 & done
            wait; cat /tmp/1 /tmp/2''').splitlines()
        expect('2つの更新', sorted(line for line in both if 'exit' in line), ['exit 0', 'exit 1'])
        assert '100' in both and '再起動を待っている。先に再起動する' in both, both
        expect_words(unit.ssh('open-nanokvm-atx back'), '再起動を待っている')
        unit.ssh('systemctl reboot')
        expect('更新したもの', unit.reset(), SECOND)


class GitHub(http.server.SimpleHTTPRequestHandler):
    """配布元の代わり。GitHubと同じく、別の場所に転送する。"""

    def __init__(self, *arguments):
        super().__init__(*arguments, directory=WORK / 'site')

    def do_GET(self):
        latest = '/ponzu07/open-nanokvm-atx/releases/latest/download/'
        if self.path.startswith(latest):
            self.send_response(302)
            self.send_header('Location', self.path.replace(latest, '/files/'))
            self.send_header('Content-Length', 0)
            self.end_headers()
        else:
            super().do_GET()

    def log_message(self, *arguments):
        pass


def publish(version, damage=b''):
    site = WORK / 'site/files'
    site.mkdir(parents=True, exist_ok=True)
    content = package(version).read_bytes()
    (site / package(version).name).write_bytes(content[:-2000] + damage + content[-2000:])
    (site / 'open-nanokvm-atx.json').write_text(json.dumps({'version': version, 'name': package(version).name}))
    shutil.copy(ROOT, site)


@scene
def download(disk):
    """パッケージを渡さなければ、配布元からダウンロードする。"""
    run('openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=github.com', '-days', 2,
        '-keyout', '/tmp/tls.key', '-out', '/tmp/tls.crt', stderr=subprocess.DEVNULL)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain('/tmp/tls.crt', '/tmp/tls.key')
    github, own = (http.server.ThreadingHTTPServer(('127.0.0.1', port), GitHub) for port in (8443, 8000))
    github.socket = context.wrap_socket(github.socket, server_side=True)
    for server in github, own:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    publish(FIRST)

    with Unit(disk, 'download') as unit:
        expect_words(unit.ssh('/files/open-nanokvm-atx try --unsigned'), 'ダウンロードできない')
        unit.ssh("""printf 'insecure\nconnect-to = "github.com:443:10.0.2.2:8443"\n' > /root/.curlrc""")
        install(unit, '/files/open-nanokvm-atx try --unsigned')
        expect_words(unit.ssh('open-nanokvm-atx update'), f'いちばん新しい{FIRST}が、もう動いている')
        publish(SECOND, damage=b'x')
        expect_words(unit.ssh('open-nanokvm-atx update'), '署名が正しくない')
        expect('残ったもの', unit.ssh('ls -A /var/lib/open-nanokvm-atx'), 'releases')
        # 自分のサーバーから
        publish(SECOND)
        unit.ssh("""rm /root/.curlrc
            echo '{"enabled": true, "url": "http://10.0.2.2:8000/files/"}' > /etc/open-nanokvm-atx/update-source.json
            open-nanokvm-atx update""")
        expect('更新したもの', unit.reset(), SECOND)


def main():
    names = sys.argv[1:] or list(SCENES)
    WORK.mkdir(parents=True, exist_ok=True)
    clean, disk = WORK / 'clean-stock.img', WORK / 'disk.img'
    make_packages()
    make_disk(clean, make_stock())
    for name in names:
        print(f'== {name}: {SCENES[name].__doc__}', flush=True)
        run('cp', '--reflink=auto', '--sparse=always', clean, disk)
        started = time.monotonic()
        SCENES[name](disk)
        print(f'== {name}: ok ({time.monotonic() - started:.0f}秒)', flush=True)


main()
