#!/usr/bin/python3
"""公式のサーバーが動く本体の中で、利用者とPCの両方の役をして、usbdevを確かめる。

PCの側も同じカーネルで動く。dummy_hcdは、本体のUSBコントローラーの代わりをして、つないだ機器を
同じカーネルのUSBホストに見せる。途中で何度か再起動するので、次に行う段階をディスクに残す。
"""

import array
import contextlib
import glob
import itertools
import json
import math
import os
import re
import select
import signal
import socket
import struct
import subprocess
import time
import urllib.request

BOOT = '/boot/usb.'
FAST = '/etc/kvm/usb-highspeed'
GADGET = '/sys/kernel/config/usb_gadget/g0'
CONTROLLER = '/sys/class/udc/dummy_udc.0'
PC = '/sys/bus/usb/devices/1-1'
USBDEV = '/usr/lib/nanokvm/usbdev'
SCRIPT = '/kvmapp/scripts/usbdev.sh'
DISK = '/kvmcomm/scripts/mount_emmc.py'
GIB = 1 << 30

INPUT = ['usbhid'] * 3
NCM = ['cdc_ncm'] * 2
RNDIS = ['rndis_host'] * 2
SERIAL = ['cdc_acm'] * 2
DRIVE = ['usb-storage']
MICROPHONE = ['snd-usb-audio'] * 2

# aのキー。本体が書くレポートと、PCのカーネルがプログラムに伝えるもの
PRESS, RELEASE = bytes([0, 0, 4, 0, 0, 0, 0, 0]), bytes(8)
PRESSED, RELEASED = (30, 1), (30, 0)


# 結果

def check(name, actual, expected=True):
    good = actual == expected
    with open('/results', 'a') as results:
        results.write('ok\n' if good else 'NG\n')
        os.fsync(results.fileno())
    print(f'ok {name}' if good else f'NG {name}: {actual!r}。期待するのは{expected!r}')


def wait(condition, seconds=30):
    end = time.monotonic() + seconds
    while not (value := condition()) and time.monotonic() < end:
        time.sleep(0.05)
    return value


# 本体の側

def run(*command):
    return subprocess.run(command, capture_output=True, text=True, errors='replace', timeout=120)


def read(path):
    with open(path, errors='replace') as file:
        return file.read().strip()


def write(path, text=''):
    with open(path, 'w') as file:
        file.write(text)


@contextlib.contextmanager
def replaced(program, script):
    """usbdevが呼ぶプログラムを、このシェルスクリプトに替える。"""
    path = '/usr/local/bin/' + program  # PATHで先に探す場所
    write(path, '#!/bin/sh\n' + script)
    os.chmod(path, 0o755)
    yield
    os.unlink(path)


def slow(program):
    return replaced(program, f'sleep 5\nexec /usr/bin/{program} "$@"\n')


def flags(*names):
    """/bootのファイルを、これだけにする。"""
    for path in glob.glob('/boot/*'):
        os.unlink(path)
    for name in names:
        write(BOOT + name)


def rebuild():
    """/bootのファイルのとおりに作り直す。"""
    return run(SCRIPT, 'restart').returncode


def journal(*filters):
    """システムの記録。書かれるのを待っているものも含める。"""
    run('journalctl', '--sync')
    return run('journalctl', '-b', '-o', 'cat', *filters).stdout


def ask(path, data=None):
    """ページと同じように、サーバーに頼む。断られたら、その理由を返す。"""
    body = None if data is None else json.dumps(data).encode()
    request = urllib.request.Request('http://127.0.0.1/api/' + path, body, {'Content-Type': 'application/json'})
    with urllib.request.urlopen(request, timeout=120) as reply:
        answer = json.load(reply)
    return answer['msg'] if answer['code'] else answer['data']


def insert(file, cdrom=False, read_only=False):
    """ページでイメージを選ぶ。空なら取り出す。"""
    return ask('storage/image/mount', {'file': file, 'cdrom': cdrom, 'readOnly': read_only}) is None


def switch(device, **kind):
    """ページで、入っていれば切り、切れていれば入れる。"""
    return ask('vm/device/virtual', {'device': device, **kind})


@contextlib.contextmanager
def keyboard_of_the_page():
    """ページがキー入力を送る接続。レポートを1つ送る関数を渡す。"""
    with socket.create_connection(('127.0.0.1', 80)) as connection:
        connection.sendall(b'GET /api/ws HTTP/1.1\r\nHost: kvm\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n'
                           b'Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: MDEyMzQ1Njc4OWFiY2RlZg==\r\n\r\n')
        connection.recv(4096)
        # WebSocketのフレーム。4つの0は、中身を変えないマスク。最後の1は、キーボードを表す
        yield lambda report: connection.sendall(bytes([0x82, 0x80 | 9, 0, 0, 0, 0, 1]) + report)


# PCの側

def functions():
    """PCのドライバーが使い始めた機能。"""
    paths = sorted(glob.glob(PC + '/1-1:1.*'), key=lambda path: int(path.rsplit('.')[-1]))
    return [os.path.basename(os.path.realpath(path + '/driver')) for path in paths]


def sees(name, *expected):
    """PCが、これだけの機能をこの順に見つける。"""
    expected = sum(expected, [])
    wait(lambda: functions() == expected)
    check(name, functions(), expected)


def nodes(pattern):
    """PCに見える機能に、カーネルが付けた名前。"""
    paths = sorted(glob.glob(f'{PC}/1-1:1.*/{pattern}'))
    return [os.path.basename(path) for path in paths]


def hidraw(number):
    names = wait(lambda: len(names := nodes('0003:*/hidraw/hidraw*')) == 3 and names)
    return '/dev/' + names[number]


def receives(number, report):
    """サーバーが/dev/hidg<number>に書いたレポートを、PCが受け取る。"""
    with open(hidraw(number), 'rb', buffering=0) as pc, open(f'/dev/hidg{number}', 'wb', buffering=0) as kvm:
        kvm.write(report)
        return bool(select.select([pc], [], [], 5)[0]) and pc.read(64) == report


def drive():
    """PCに見えるドライブの名前と、最初の512バイト。"""
    def look():
        for name in nodes('host*/target*/*/block/*'):
            # 開くと、PCのカーネルは中身が入ったかどうかを見に行く
            with contextlib.suppress(OSError), open('/dev/' + name, 'rb') as disk:
                if data := disk.read(512):
                    return name, data

    return wait(look) or (None, None)


def in_pc(*command):
    return run('ip', 'netns', 'exec', 'pc', *command)


def network_card():
    """PCに見えるネットワークを、本体とは別の、PCの中に置く。"""
    interface = wait(lambda: nodes('net/*'))[0]
    run('ip', 'link', 'set', interface, 'netns', 'pc')
    in_pc('ip', 'link', 'set', interface, 'up')
    return interface


def lease():
    """PCのMACアドレスと、DHCPでもらったもの。"""
    interface = network_card()
    write('/run/lease', '#!/bin/sh\n[ "$1" = bound ] || exit 0\n'
          'ip address add "$ip/$mask" dev "$interface"\n'
          '[ -z "$router" ] || ip route add default via "$router"\n'
          'echo "address $ip/$mask router $router dns $dns lease $lease"\n')
    os.chmod('/run/lease', 0o755)
    result = in_pc('busybox', 'udhcpc', '-i', interface, '-n', '-q', '-t', '20', '-T', '1', '-s', '/run/lease')
    found = re.search(r'^address (\S+)\.(1\d\d|200)/(.*)', result.stdout, re.M)
    mac = in_pc('cat', f'/sys/class/net/{interface}/address').stdout.strip()
    # 末尾は、100から200までのどれかになる
    return mac, f'address {found[1]}.X/{found[3]}' if found else result.stdout + result.stderr


def pc_address():
    return re.search(r'inet (10\S+)/', in_pc('ip', '-4', 'address').stdout)[1]


def pings(space, address):
    enter = ['ip', 'netns', 'exec', space] if space else []
    return run(*enter, 'busybox', 'ping', '-c', '1', '-W', '3', address).returncode == 0


def crossing(pc, kvm):
    """本体を通り抜けて届く、(差出人、宛て先)の組。IPv6と、差出人のアドレスを偽ったものも試す。"""
    interface = re.search(r'usb\d', in_pc('ip', '-o', 'link').stdout)[0]
    in_pc('ip', 'route', 'replace', 'default', 'via', kvm)
    in_pc('ip', 'address', 'add', '192.0.2.77/32', 'dev', 'lo')
    in_pc('ip', 'address', 'add', '2001:db8:9::2/64', 'dev', interface, 'nodad')
    in_pc('ip', 'route', 'replace', 'default', 'via', '2001:db8:9::1')
    run('ip', 'address', 'add', '2001:db8:9::1/64', 'dev', 'usb0', 'nodad')

    def received(space):
        # 差出人を偽ると返事が戻らないので、届いた側で数える
        return run('ip', 'netns', 'exec', space, 'nstat', '-asz', 'IcmpInEchos', 'Icmp6InEchos').stdout

    def passes(source, target, *ping):
        before = received(target)
        run('ip', 'netns', 'exec', source, 'busybox', 'ping', '-c', '1', '-W', '1', *ping)
        return received(target) != before

    return sorted({way[:2] for way in (
        ('pc', 'lan', '192.0.2.2'), ('pc', 'lan', '2001:db8:1::2'), ('pc', 'lan', '-I', '192.0.2.77', '192.0.2.2'),
        ('pc', 'vpn', '198.51.100.2'), ('pc', 'vpn', '2001:db8:2::2'), ('pc', 'vpn', '-I', '192.0.2.77', '198.51.100.2'),
        ('lan', 'pc', pc), ('lan', 'pc', '2001:db8:9::2'), ('vpn', 'pc', pc), ('vpn', 'pc', '2001:db8:9::2'),
    ) if passes(*way)})


def heard():
    """本体が1000Hzを2秒間鳴らし、PCが4秒間録音する。(音のあるコマ数、符号の変わった回数、左右が同じか)"""
    period = array.array('h')
    for frame in range(48):
        period.extend([round(10000 * math.sin(math.tau * (frame + 0.5) / 48))] * 2)
    card = wait(lambda: nodes('sound/card*'))[0].removeprefix('card')
    sound = ['-q', '-f', 'S16_LE', '-r', '48000', '-c', '2', '-t', 'raw']
    recorder = subprocess.Popen(['arecord', *sound, '-D', f'hw:{card},0', '-d', '4', '/run/recorded'])
    time.sleep(1)
    subprocess.run(['aplay', *sound, '-D', 'plughw:UAC2Gadget,0', '--buffer-size=4096'], input=period.tobytes() * 2000)
    recorder.wait()
    with open('/run/recorded', 'rb') as file:
        recorded = array.array('h', file.read())
    left = [value for value in recorded[::2] if value]
    changes = sum(a * b < 0 for a, b in itertools.pairwise(left))
    return len(left), changes, recorded[::2] == recorded[1::2]


def typed(count, hold=0, restart=False, asleep=False, wake=lambda: None):
    """ページでaを押して離し、PCのカーネルがプログラムに伝えたキーを返す。"""
    keys = []

    def listen(seconds):
        while select.select([pc], [], [], seconds)[0]:
            for _, _, kind, code, value in struct.iter_unpack('qqHHi', pc.read(24 * 64)):
                if kind == 1 and value != 2:  # 押し続けている間の繰り返しは数えない
                    keys.append((code, value))

    with keyboard_of_the_page() as send:
        if restart:
            rebuild()
        keyboard = wait(lambda: len(names := nodes('0003:*/input/input*/event*')) == 3 and names)[0]
        with open('/dev/input/' + keyboard, 'rb', buffering=0) as pc:
            if asleep:
                write(PC + '/power/autosuspend_delay_ms', '300')
                write(PC + '/power/control', 'auto')
                check('PCが寝る', wait(lambda: read(CONTROLLER + '/device/gadget.0/suspended') == '1'))
            for _ in range(count):
                send(PRESS)
                listen(hold)
                send(RELEASE)
                listen(0.05)
            wake()
            listen(2)
    return keys


# 段階。1つ終わるごとに再起動する

def everything():
    run('ip', 'netns', 'add', 'pc')
    after_boot()
    names()
    hid_only()
    serial()
    refused()
    garbage()
    network()
    sharing()
    typing()
    sleeping()
    at_the_same_time()
    interrupted()
    never_giving_up()
    creating_the_disk()
    every_combination()
    swapping_while_in_use()
    busy_system()
    switches()
    refreshing_the_disk()
    microphone()
    stuck()
    flags('disk1.emmc')


def after_boot():
    check('起動して、失敗したユニットがない', run('systemctl', 'is-system-running', '--wait').stdout.strip(), 'running')
    units = ['usbdev.service', 'usbdev-disk.service', 'usbdev-guard.service']
    check('3つのユニットが動いている', run('systemctl', 'is-active', *units).stdout.split(), ['active'] * 3)
    sees('設定がなければ、キーボードとマウスだけ', INPUT)
    check('サーバーが使う場所', [os.path.realpath('/dev/shm/kvmapp'), os.path.isdir('/dev/shm/tmp')],
          [os.path.realpath('/kvmapp'), True])
    check('仮想ディスクは、まだない', os.path.exists('/exfat.img'), False)
    write('/data/test')
    check('/dataは純正の/dataで、書き込める', os.path.exists('/stock/data/test'))


def names():
    attributes = ['idVendor', 'idProduct', 'bcdDevice', 'manufacturer', 'product', 'serial', 'configuration',
                  'bmAttributes', 'bMaxPower', 'speed']
    check('番号と名前は純正と同じ', [read(f'{PC}/{name}') for name in attributes],
          ['3346', '1009', '0623', 'sipeed', 'NanoKVMPro', '0123456789ABCDEF', 'NanoKVMPro', 'a0', '200mA', '12'])
    roles = [read(path + '/bInterfaceSubClass') + read(path + '/bInterfaceProtocol')
             for path in sorted(glob.glob(PC + '/1-1:1.*'))]
    check('BIOSが使うのは、キーボードと相対位置のマウス', roles, ['0101', '0102', '0000'])
    reports = [PRESS, bytes([1, 5, 251, 1]), bytes([0, 0xff, 0x3f, 0, 0x40, 0])]
    check('キーとマウスの操作がPCに届く', [receives(*report) for report in enumerate(reports)], [True] * 3)

    check('2回続けて止めてもよい', [run(SCRIPT, 'stop').returncode for _ in range(2)], [0, 0])
    check('止めると、PCから消える', wait(lambda: not os.path.exists(PC)))
    write('/boot/usb.vid', '0x046d\n')
    write('/boot/usb.product', 'USB Receiver\n')
    write(FAST)
    rebuild()
    sees('止めたあとでも、作り直せる', INPUT)
    check('/bootで名前を、/etc/kvmで速さを変えられる',
          [read(f'{PC}/{name}') for name in ('idVendor', 'product', 'speed')], ['046d', 'USB Receiver', '480'])
    os.unlink(FAST)
    flags()


def hid_only():
    flags('ncm', 'uac2', 'disk0')
    check('HIDだけにする', ask('hid/mode', {'mode': 'hid-only'}), None)
    sees('HIDだけのとき、PCに見えるもの', INPUT)
    check('ページにも、そう見える', ask('hid/mode'), {'mode': 'hid-only'})
    check('HIDだけのまま、リセットする', ask('hid/reset', {}), None)
    sees('リセットのあとも、HIDだけ', INPUT)
    check('元に戻す', ask('hid/mode', {'mode': 'normal'}), None)
    sees('元に戻る', NCM, INPUT, DRIVE, MICROPHONE)
    check('ページにも、戻ったと見える', ask('hid/mode'), {'mode': 'normal'})


def serial():
    flags('acm')
    check('シリアルを足す', rebuild(), 0)
    sees('シリアル', INPUT, SERIAL)
    pc = os.open('/dev/' + nodes('tty/ttyACM*')[0], os.O_RDWR | os.O_NOCTTY)
    kvm = os.open('/dev/ttyGS0', os.O_RDWR | os.O_NOCTTY)
    for port in (pc, kvm):
        subprocess.run(['stty', 'raw', '-echo'], stdin=port)
    os.write(pc, b'to the kvm')
    os.write(kvm, b'to the pc')
    time.sleep(0.5)
    check('シリアルで、両方向に届く', [os.read(kvm, 99), os.read(pc, 99)], [b'to the kvm', b'to the pc'])
    start = time.monotonic()
    check('開いたままでも、作り直せる', rebuild(), 0)
    check('待たされない', time.monotonic() - start < 10)
    flags()
    check('シリアルをやめる', rebuild(), 0)
    sees('シリアルが消える', INPUT)
    os.close(pc)
    os.close(kvm)


def refused():
    flags('acm', 'rndis', 'ncm', 'uac2', 'disk0')
    result = run(USBDEV, 'restart')
    check('多すぎるとき、外したことを終了コードで表す', result.returncode, 3)
    check('何を外したかを表示する', re.findall(r'(\w+\.\w+)を外した', result.stderr), ['acm.usb0', 'rndis.usb0'])
    sees('ページで選べるものは残る', NCM, INPUT, DRIVE, MICROPHONE)
    before = journal('-t', 'usbdev').count('を外した')
    check('サーバーには成功に見える', rebuild(), 0)
    check('記録にも残る', journal('-t', 'usbdev').count('を外した') - before, 2)
    flags()


def garbage():
    flags('ncm', 'disk0')
    for name, content in {
        'usb.vid': b'zzz', 'usb.product': b'x' * 300, 'usb.serialnumber': bytes([255, 0, 1]),
        'disk.inquiry_string': b'y' * 99, 'ncm.host_mac': b'zz', 'ncm.dev_mac': b'ff:ff:ff:ff:ff:ff',
        'ncm.ipv4': b'999.1.1.1/99', 'ncm.dns': b'example', 'ncm.forward': b'eth0"; drop',
    }.items():
        with open('/boot/' + name, 'wb') as file:
            file.write(content)
    result = run(USBDEV, 'restart')
    print('   ' + result.stderr.strip().replace('\n', '\n   '))
    check('使えない設定があっても、成功する', result.returncode, 0)
    sees('使えない設定があっても、全部見える', NCM, INPUT, DRIVE)
    check('使えない設定は、元の値にする', [read(PC + '/idVendor'), read(PC + '/product')], ['3346', 'NanoKVMPro'])
    check('通信もできる', lease(), ('72:a3:f7:c9:4c:01', 'address 10.95.187.X/24 router  dns  lease 864000'))
    check('使い方を間違えると、エラーになる', [run(USBDEV, *verb).returncode for verb in ([], ['x'], ['disk'], ['disk', 'x'])],
          [1] * 4)
    check('roleは、受け付けて何もしない', [run(USBDEV, 'role', 'host').returncode, functions()], [0, NCM + INPUT + DRIVE])
    flags()


def network():
    for name, function, expected in (
        ('ncm', NCM, ('72:a3:f7:c9:4c:01', 'address 10.95.187.X/24 router  dns  lease 864000')),
        ('rndis', RNDIS, ('0e:5a:15:60:87:01', 'address 10.95.186.X/24 router  dns  lease 864000')),
    ):
        flags(name)
        check(f'{name}を足す', rebuild(), 0)
        sees(f'{name}がPCに見える', function, INPUT)
        check(f'{name}で、PCが純正と同じアドレスをもらう', lease(), expected)
        check(f'{name}で、PCから本体に届く', pings('pc', expected[1].split()[1].replace('X/24', '1')))
        check(f'{name}で、本体からPCに届く', pings(None, pc_address()))
    flags('ncm')
    write('/boot/ncm.ipv4', '172.31.5.1/16\n')
    write('/boot/ncm.dns', '192.0.2.53\n192.0.2.54\n')
    rebuild()
    sees('アドレスを決めたNCM', NCM, INPUT)
    check('/bootのアドレスとDNSを使う', lease()[1],
          'address 172.31.5.X/16 router  dns 192.0.2.53 192.0.2.54 lease 864000')

    flags()
    rebuild()
    check('ネットワークをやめると、設定が消える', glob.glob('/run/systemd/network/*'), [])
    flags('ncm')
    with replaced('nft', 'echo broken >&2\nexit 1\n'):
        errors = [run(USBDEV, 'restart').stderr for _ in range(2)]
    check('転送を断れなければ、毎回知らせて、ネットワークも使わせない',
          [*('broken' in error for error in errors), glob.glob('/run/systemd/network/*')], [True, True, []])


def sharing():
    """USBの先のPCに、本体のLANを使わせる。使わせないときは、本体がほかの理由で転送していても通さない。"""
    for space, name, net, net6 in (('lan', 'eth0', '192.0.2.', '2001:db8:1::'), ('vpn', 'wg0', '198.51.100.', '2001:db8:2::')):
        run('ip', 'netns', 'add', space)
        run('ip', 'link', 'add', name, 'type', 'veth', 'peer', 'name', 'eth0', 'netns', space)
        for ip, interface, number in ((['ip'], name, '1'), (['ip', '-n', space], 'eth0', '2')):
            run(*ip, 'link', 'set', interface, 'up')
            run(*ip, 'address', 'add', net + number + '/24', 'dev', interface)
            run(*ip, 'address', 'add', net6 + number + '/64', 'dev', interface, 'nodad')
        for gateway in (net, net6):
            run('ip', '-n', space, 'route', 'add', 'default', 'via', gateway + '1')
    write('/proc/sys/net/ipv4/ip_forward', '0')
    write('/proc/sys/net/ipv6/conf/all/forwarding', '1')
    flags('ncm')
    write('/boot/ncm.forward', 'eth0\n')
    check('LANを使わせる', rebuild(), 0)
    sees('LANを使わせるNCM', NCM, INPUT)
    check('PCは、ルーターとDNSももらう', lease()[1],
          'address 10.95.187.X/24 router 10.95.187.1 dns 8.8.8.8 8.8.4.4 lease 864000')
    script = 'import socket; print(socket.create_server(("", 8000)).accept()[1][0])'
    listener = subprocess.Popen(['ip', 'netns', 'exec', 'lan', 'python3', '-c', script], stdout=subprocess.PIPE, text=True)
    time.sleep(2)
    in_pc('python3', '-c', 'import socket; socket.create_connection(("192.0.2.2", 8000), 5)')
    with contextlib.suppress(subprocess.TimeoutExpired):
        listener.wait(5)
    listener.kill()
    check('PCからLANへは、本体のアドレスで届く', listener.stdout.read(), '192.0.2.1\n')
    check('本体から、PCとほかのネットワークへは届く', [pings(None, pc_address()), pings(None, '198.51.100.2')], [True, True])
    check('LANから本体へは届く', pings('lan', '192.0.2.1'))
    check('PCからLANのほかは、通さない', crossing(pc_address(), '10.95.187.1'), [('pc', 'lan')])
    write('/boot/ncm.forward', 'wg0\n')
    rebuild()
    lease()
    check('使わせる先を変えられる', crossing(pc_address(), '10.95.187.1'), [('pc', 'vpn')])
    flags('ncm')
    rebuild()
    sees('LANを使わせないNCM', NCM, INPUT)
    check('やめると、PCはルーターをもらわない', lease()[1], 'address 10.95.187.X/24 router  dns  lease 864000')
    check('やめると、何も通さない', crossing(pc_address(), '10.95.187.1'), [])

    write('/boot/ncm.dhcp')
    write('/boot/ncm.forward', 'eth0\n')
    rebuild()
    sees('PCからアドレスをもらうNCM', NCM, INPUT)
    interface = network_card()
    in_pc('ip', 'address', 'add', '203.0.113.1/24', 'dev', interface)
    write('/run/udhcpd.conf', f'start 203.0.113.50\nend 203.0.113.50\ninterface {interface}\n'
          'lease_file /run/udhcpd.leases\npidfile /run/udhcpd.pid\noption subnet 255.255.255.0\noption router 203.0.113.1\n')
    write('/run/udhcpd.leases')
    server = subprocess.Popen(['ip', 'netns', 'exec', 'pc', 'busybox', 'udhcpd', '-f', '/run/udhcpd.conf'],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    route = wait(lambda: run('ip', 'route', 'show', 'default').stdout.strip())
    check('PCからもらった経路は、LANより後に使う', re.sub(' dev .* metric', ' metric', route),
          'default via 203.0.113.1 metric 2048')
    server.terminate()
    check('PCからアドレスをもらうときも、何も通さない', crossing('203.0.113.1', '203.0.113.50'), [])
    for name in ('eth0', 'wg0'):
        run('ip', 'link', 'del', name)
    flags()


def typing():
    rebuild()
    sees('キーボード', INPUT)
    check('続けて50回押しても、全部届く', typed(50) == [PRESSED, RELEASED] * 50)
    check('作り直した直後の入力も届く', typed(3, restart=True), [PRESSED, RELEASED] * 3)


def sleeping():
    check('キーを1回押すと、寝ているPCが起きて、押して離したことが届く', typed(1, 0.06, asleep=True), [PRESSED, RELEASED])

    def wake():
        time.sleep(3)
        write(PC + '/power/control', 'on')

    write('/sys/module/dummy_hcd/parameters/ignore_wakeup', '1')
    keys = typed(1, 0.06, asleep=True, wake=wake)
    check('起こせないPCが自分で起きたとき、押したままにならない', keys in ([], [PRESSED, RELEASED]))
    write('/sys/module/dummy_hcd/parameters/ignore_wakeup', '0')


def at_the_same_time():
    flags('ncm', 'uac2')
    verbs = ['restart', 'hid-only', 'stop', 'start', 'restart', 'restart']
    processes = [subprocess.Popen([SCRIPT, verb]) for verb in verbs]
    check('何人かが同時に操作しても、どれも成功する', [process.wait(60) for process in processes], [0] * 6)
    rebuild()
    sees('そのあとも、正しく見える', NCM, INPUT, MICROPHONE)
    check('ほかの利用者は、操作を待たせられない',
          run('setpriv', '--reuid=65534', '--clear-groups', 'test', '-r', '/run/usbdev.lock').returncode, 1)
    flags()


def interrupted():
    """PCから外している間に、呼んだ側がいなくなる。"""
    def unplugged():
        return not read(GADGET + '/UDC')

    def answers():
        with contextlib.suppress(OSError):
            return ask('hid/mode')

    rebuild()
    process = subprocess.Popen([SCRIPT, 'restart'], start_new_session=True)
    wait(unplugged)
    os.killpg(process.pid, signal.SIGHUP)
    process.wait()
    sees('端末を閉じても、つなぎ直す', INPUT)
    rebuild()
    process = subprocess.Popen(['busybox', 'wget', '-qO/dev/null', '--post-data={}', 'http://127.0.0.1/api/hid/reset'],
                               stderr=subprocess.DEVNULL)
    wait(unplugged)
    run('systemctl', 'kill', '--kill-whom=main', '--signal=KILL', 'nanokvm')
    process.wait()
    sees('サーバーが落ちても、つなぎ直す', INPUT)
    wait(answers)
    check('次のサーバーから、キーが届く', typed(1), [PRESSED, RELEASED])
    flags('ncm')
    write('/boot/ncm.dns', 'example')
    reader, writer = os.pipe()
    os.close(reader)
    subprocess.run([SCRIPT, 'restart'], stderr=writer)
    os.close(writer)
    sees('知らせを読む相手がいなくても、つなぎ直す', NCM, INPUT)
    flags()


def never_giving_up():
    """systemdは、普通は、10秒に5回始めると諦める。"""
    check('何度続けてやり直してもよい', [run('systemctl', 'restart', 'usbdev').returncode for _ in range(6)], [0] * 6)
    run('systemctl', 'stop', 'usbdev')
    run('mount', '-t', 'tmpfs', 'empty', '/sys/class/udc')
    run('systemctl', 'start', 'usbdev')
    time.sleep(10)
    run('umount', '/sys/class/udc')
    sees('USBコントローラーが遅れて現れても、つなぐ', INPUT)


def creating_the_disk():
    write('/exfat.img', 'precious')
    check('利用者が置いた/exfat.imgは消さない', [run(DISK, 'restart').returncode, read('/exfat.img')], [0, 'precious'])
    os.unlink('/exfat.img')
    os.makedirs('/data/folder', exist_ok=True)
    write('/data/folder/file', 'precious')
    before = sorted(os.listdir('/data'))
    space = os.statvfs('/')
    run('fallocate', '-l', str(space.f_bavail * space.f_frsize - 9 * GIB), '/full')
    result = run(DISK, 'start')
    check('空きが足りなければ、作らない', result.returncode, 1)
    print('   ' + result.stderr.strip())
    os.unlink('/full')
    os.mkdir('/data/nas')
    run('mount', '-t', 'tmpfs', 'nas', '/data/nas')
    write('/data/nas/file', 'precious')
    result = run(DISK, 'start')
    check('/dataの下にNASなどがあれば、何も消さない',
          [result.returncode, read('/data/nas/file'), read('/data/folder/file')], [1, 'precious', 'precious'])
    print('   ' + result.stderr.strip())
    run('umount', '/data/nas')
    os.rmdir('/data/nas')
    with replaced('mkfs.exfat', 'echo broken >&2\nexit 1\n'):
        result = run(DISK, 'start')
    check('作れなければ、理由を表示する', [result.returncode, 'broken' in result.stderr], [1, True])
    check('作れなければ、何も消さない', [sorted(os.listdir('/data')), read('/data/folder/file')], [before, 'precious'])
    check('作りかけを残さない', glob.glob('/stock/exfat*') + glob.glob('/exfat*'), [])

    space = os.statvfs('/')
    check('ページで初めて入れると、仮想ディスクを作る', switch('disk', type='emmc'), None)
    sees('PCに見える', INPUT, DRIVE)
    check('システムに5GiB残す', abs(os.path.getsize('/exfat.img') - (space.f_bavail * space.f_frsize - 5 * GIB)) < 1 << 20)
    check('/dataは空になる', [os.listdir('/data'), os.listdir('/stock/data')], [[], []])
    write('/data/日本語.txt', 'こんにちは')
    check('もう1回作っても、中身は残る', [run(DISK, 'start').returncode, os.listdir('/data')], [0, ['日本語.txt']])

    with open('/data/test.img', 'wb') as image:
        image.write(bytes(range(256)) * 8192)
    with open('/large.iso', 'wb') as image:
        image.write(b'a cd  ' * 2048)
        image.seek(9 * GIB // 2)
        image.write(b'the end of a large image'.ljust(2048))


def every_combination():
    """ページで選べる組み合わせを全部。"""
    rebuild()  # 仮想ディスクの最初の512バイトから、本体が書いたときの、使用中の印を消す
    with open('/data/test.img', 'rb') as image, open('/large.iso', 'rb') as cd, open('/exfat.img', 'rb') as disk:
        first = {'image': image.read(512), 'cd': cd.read(512), 'disk': disk.read(512), None: None}
    for fast, ncm, uac2, kind in itertools.product((False, True), (False, True), (False, True), first):
        if fast != os.path.exists(FAST):
            write(FAST)
        flags(*['ncm'] * ncm, *['uac2'] * uac2, *['disk1.emmc'] * (kind == 'disk'))
        if kind in ('image', 'cd'):
            good = insert('/data/test.img' if kind == 'image' else '/large.iso', cdrom=kind == 'cd')
        else:
            good = rebuild() == 0
        expected = NCM * ncm + INPUT + DRIVE * (kind is not None) + MICROPHONE * uac2
        wait(lambda: functions() == expected)
        device, data = drive() if kind else (None, None)
        name = f'{"High" if fast else "Full"} Speed、NCM {ncm:d}、マイク{uac2:d}、ドライブ{kind or "なし"}'
        check(name, [good, functions(), device, data == first[kind], receives(0, PRESS), receives(0, RELEASE)],
              [True, expected, {'image': 'sda', 'disk': 'sda', 'cd': 'sr0'}.get(kind), True, True, True])
        if kind == 'cd' and ncm and uac2:
            check('CDの名前', [read('/sys/block/sr0/device/vendor'), read('/sys/block/sr0/device/model')],
                  ['sipeed', 'Optical Drive'])
            with open('/dev/sr0', 'rb') as cd:
                cd.seek(9 * GIB // 2)
                check('4GBを超えるCDの、最後まで読める', cd.read(24), b'the end of a large image')
        if ncm and uac2 and kind == 'image':
            check('全部入れても、マイクの音が切れない', heard(), (96000, 3999, True))
            check('全部入れても、PCがアドレスをもらう', lease()[1], 'address 10.95.187.X/24 router  dns  lease 864000')
    os.unlink(FAST)
    flags()


def swapping_while_in_use():
    """PCがCDを読んでいる途中で、ページで別のイメージを選ぶ。"""
    insert('/large.iso', cdrom=True)
    check('PCに、CDが見える', drive()[0], 'sr0')
    reader = subprocess.Popen(['busybox', 'dd', 'if=/dev/sr0', 'of=/dev/null', 'bs=1M'], stderr=subprocess.DEVNULL)
    time.sleep(1)
    insert('/data/test.img')
    reader.wait()
    check('読んでいる途中で替えても、PCは別のドライブだと気づく', drive(), ('sda', bytes(range(256)) * 2))
    flags()


def busy_system():
    """パッケージを入れている間などは、systemctlの返事が遅い。"""
    flags('ncm')
    with slow('systemctl'):
        process = subprocess.Popen([SCRIPT, 'restart'])
        time.sleep(3)
        check('ネットワークの設定を待たずに、PCにつなぐ', read(GADGET + '/UDC') != '')
        process.wait()
        insert('/large.iso', cdrom=True)
    check('ネットワークがあっても、CDがディスクに見えることはない', drive()[0], 'sr0')
    flags()


def switches():
    """ページのスイッチを、順に押す。"""
    rebuild()
    check('ネットワーク、マイク、仮想ディスクを入れる',
          [switch('network'), switch('mic'), switch('disk', type='emmc')], [None] * 3)
    sees('3つとも見える', NCM, INPUT, DRIVE, MICROPHONE)
    check('ページにも、そう見える', ask('vm/device/virtual'), {
        'isNetworkEnabled': True, 'isMicEnabled': True, 'mountedDisk': 'emmc', 'isEmmcExist': True, 'isSdCardExist': False})
    check('イメージを入れる', insert('/data/test.img', read_only=True))
    check('PCには、イメージが見える', drive()[1], bytes(range(256)) * 2)
    check('書き込めない', read('/sys/block/sda/ro'), '1')
    check('仮想ディスクは引っ込む', ask('vm/device/virtual')['mountedDisk'], '')
    # PCが開いている間は、断られる
    check('イメージを出す', wait(lambda: insert('')))
    sees('仮想ディスクが戻る', NCM, INPUT, DRIVE, MICROPHONE)
    check('PCには、仮想ディスクが見える', drive()[1][3:11], b'EXFAT   ')
    check('キーも届く', typed(1), [PRESSED, RELEASED])
    check('全部やめる', [switch('network'), switch('mic'), switch('disk', type='emmc')], [None] * 3)
    sees('キーボードとマウスだけに戻る', INPUT)


@contextlib.contextmanager
def disk_in_the_pc():
    """PCが、仮想ディスクを開いて使う。"""
    os.makedirs('/run/pc', exist_ok=True)
    check('PCが、仮想ディスクを開く', run('mount', '-t', 'exfat', f'/dev/{drive()[0]}', '/run/pc').returncode, 0)
    yield
    run('umount', '/run/pc')


def refreshing_the_disk():
    write('/data/from-the-kvm.txt')
    os.utime('/data/from-the-kvm.txt', (0, 1e9))  # 次に読んだ日時を、カーネルが記録しようとする
    flags('disk1.emmc')
    rebuild()
    with disk_in_the_pc():
        check('本体が書いたばかりのものも、PCに見える', sorted(os.listdir('/run/pc')),
              ['from-the-kvm.txt', 'test.img', '日本語.txt'])
        check('PCに、検査を勧められない', 'not properly unmounted' in run('dmesg').stdout, False)
        write('/run/pc/from-the-pc.txt', 'hello')
    read('/data/from-the-kvm.txt')
    os.sync()
    with disk_in_the_pc():
        check('本体がファイルを読むだけでは、PCが書いたものは消えない', os.path.exists('/run/pc/from-the-pc.txt'))
    with open('/data/test.img', 'rb'):
        result = run(DISK, 'restart')
        check('使っている間は、読み直せない', [result.returncode, os.path.exists('/data/test.img')], [1, True])
        print('   ' + result.stderr.strip())
    check('ページで更新する', ask('vm/device/virtual/refresh', {'device': 'emmc'}), None)
    check('PCが書いたものが、本体に見える', read('/data/from-the-pc.txt'), 'hello')
    with slow('mount'):
        process = subprocess.Popen([DISK, 'restart'], start_new_session=True)
        wait(lambda: not os.path.exists('/data/from-the-pc.txt'))
        os.killpg(process.pid, signal.SIGTERM)
        process.wait()
    check('途中でサーバーが落ちても、読み直す', os.path.exists('/data/from-the-pc.txt'))

    def survives():
        run(DISK, 'restart')
        time.sleep(0.5)
        return os.path.exists('/data/test.img')

    check('何度読み直しても、あとからsystemdに外されない', all(survives() for _ in range(20)))
    with disk_in_the_pc():
        write('/run/pc/last.txt')
    flags()
    rebuild()
    check('更新しなくても、PCから外せば読み直す', os.path.exists('/data/last.txt'))


def microphone():
    flags('uac2')
    for speed in ('Full', 'High'):
        rebuild()
        sees(f'{speed} Speedのマイク', INPUT, MICROPHONE)
        check(f'{speed} Speedで、マイクの音が切れない', heard(), (96000, 3999, True))
        write(FAST)
    os.unlink(FAST)


def stuck():
    """PCが機器を見つけ損ねたまま、画面を出している。"""
    hub = '/sys/bus/usb/devices/usb1/authorized_default'
    write(hub, '0')
    rebuild()
    check('PCが途中で止まる', wait(lambda: read(CONTROLLER + '/state') == 'default'))
    write(hub, '1')
    start = time.time()
    write('/sys/module/dummy_hcd/parameters/width', '2560')
    wait(lambda: functions() == INPUT + MICROPHONE, 120)
    check('90秒でつなぎ直す', 85 < time.time() - start < 110)
    sees('つなぎ直すと使える', INPUT, MICROPHONE)
    write('/sys/module/dummy_hcd/parameters/width', '0')
    log = journal('-u', 'usbdev-guard')
    print('   ' + log.strip().replace('\n', '\n   '))
    check('つなぎ直したことを、1回だけ記録する', log.count('つなぎ直す'), 1)


def disk_after_a_reboot():
    check('再起動しても、失敗したユニットがない', run('systemctl', 'is-system-running', '--wait').stdout.strip(), 'running')
    check('仮想ディスクの中身が残っている', read('/data/日本語.txt'), 'こんにちは')
    check('仮想ディスクを、きちんと閉じてから再起動した',
          ['not properly unmounted' in run('dmesg').stdout, 'Failed unmounting' in run('journalctl', '-b', '-1').stdout],
          [False, False])
    sees('PCにも見える', INPUT, DRIVE)
    flags()
    rebuild()
    check('仮想ディスクを消す', [run(DISK, 'remove').returncode, os.path.exists('/exfat.img'), os.listdir('/data')], [0, False, []])
    write('/data/file', 'precious')
    cut_the_power('mkfs.exfat', '/usr/sbin/mkfs.exfat "$@"')


def cut_the_power(program, first=''):
    """仮想ディスクを作る途中で、usbdevが呼ぶプログラムの代わりに電源を切る。"""
    os.sync()
    with replaced(program, f'{first}\nexec busybox reboot -n -f\n'):
        run(DISK, 'start')
    check('電源が切れる', False)


def disk_after_a_power_cut_while_formatting():
    check('フォーマット中に電源が切れても、前の/dataのまま', [os.path.exists('/exfat.img'), read('/data/file')], [False, 'precious'])
    cut_the_power('mount')


def disk_after_a_power_cut_before_mounting():
    check('マウントの直前に電源が切れても、仮想ディスクができている',
          [run('findmnt', '-n', '-o', 'FSTYPE', '/data').stdout.split()[-1:], os.listdir('/data'), os.listdir('/stock/data')],
          [['exfat'], [], []])
    write('/data/file')
    check('書き込める', os.listdir('/data'), ['file'])
    write('/etc/open-nanokvm-atx/server.txt', 'pikvm\n')


def pikvm():
    check('PiKVMのときも、失敗したユニットがない', run('systemctl', 'is-system-running', '--wait').stdout.strip(), 'running')
    units = ['usbdev.service', 'usbdev-disk.service', 'usbdev-guard.service']
    check('PiKVMのときは、ディスクだけを用意する', run('systemctl', 'is-active', *units).stdout.split(), ['inactive', 'active', 'inactive'])
    check('USBコントローラーに触らない', os.listdir('/sys/kernel/config/usb_gadget'), [])

    def owner():
        return run('stat', '-c', '%G %a', '/data').stdout.strip()

    check('kvmdグループが、仮想ディスクに書ける', owner(), 'kvmd 775')
    run(DISK, 'remove')
    check('kvmdグループが、/dataに書ける', owner(), 'kvmd 2775')


STAGES = [
    everything,
    disk_after_a_reboot,
    disk_after_a_power_cut_while_formatting,
    disk_after_a_power_cut_before_mounting,
    pikvm,
]


def main():
    stage = int(read('/stage')) if os.path.exists('/stage') else 0
    write('/stage', str(stage + 1))
    # replacedで置いたものを、再起動のあとに残さない
    run('mount', '-t', 'tmpfs', 'replaced', '/usr/local/bin')
    print(f'-- {STAGES[stage].__name__}')
    try:
        STAGES[stage]()
    except Exception as error:
        check(f'{STAGES[stage].__name__}を最後まで行う', repr(error), None)
    check('カーネルに異常がない', re.findall('(?:BUG|WARNING|Oops|Call trace).*', run('dmesg').stdout), [])
    if stage + 1 < len(STAGES):
        run('systemctl', 'reboot')
        return
    results = read('/results').split()
    print(f'すべてよい({len(results)}件)' if 'NG' not in results else f'{results.count("NG")}件が期待と違う')
    run('systemctl', 'poweroff')


main()
