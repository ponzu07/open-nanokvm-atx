"""試験用の基板: 実機と同じ並びのディスクを作り、qemuで起動して、SSHで入る。"""

import json
import os
import random
import re
import shutil
import socket
import struct
import subprocess
import tempfile
import time
from pathlib import Path

BUILD = Path('target/board')
STAGE = Path('target/stage')
WORK = BUILD / 'work'
RAM = Path('/dev/shm/ram')
KEY = Path('/tmp/key')
SSH = ['ssh', '-i', str(KEY), '-o', 'LogLevel=ERROR', '-o', 'ConnectTimeout=5', '-o', 'StrictHostKeyChecking=no',
       '-o', 'UserKnownHostsFile=/dev/null', 'root@127.0.0.1']
# SSHで入る先と、そこへつながる手元のポート。10.0.2.15は、DHCPで配られるアドレス
DHCP, FIXED, SPARE = '10.0.2.15:22', '10.0.2.77:22', '10.0.2.15:2222'
PORTS = {DHCP: 2215, FIXED: 2277, SPARE: 2222}
PASSWORD = 'stock-password'


def run(*command, **options):
    return subprocess.run([str(word) for word in command], check=True, text=True, **options)


def output(*command, **options):
    return run(*command, stdout=subprocess.PIPE, **options).stdout.strip()


BOOTARGS = output('fdtget', BUILD / 'board.dtb', '/chosen', 'bootargs')


def partitions():
    """カーネルに渡す並びから、区画ごとの先頭のバイトを求める。"""
    start = 0
    for size, unit, name in re.findall(r'(\d+|-)([KM]?)\((\w+)\)', BOOTARGS):
        yield name, start
        start += int(size) * {'K': 1 << 10, 'M': 1 << 20}[unit] if size != '-' else 0


KERNEL, BOOT, ROOTFS = (dict(partitions())[name] for name in ('kernel', 'boot', 'rootfs'))
ROOTFS_SIZE = 3 << 30


def record(version):
    """導入のプログラムが、カーネルの区画の後ろ半分の先頭に書く、リリースの記録(docs/boot.md)。ログインがあったことにする。"""
    words = struct.pack('<I64s436x', 1, version.encode())
    total = 1
    for word, in struct.iter_unpack('<I', words):
        total = (total << 1 & 0xffffffff | total >> 31) ^ word
    return b'ONKA' + struct.pack('<I', total) + words


def make_disk(disk):
    """純正のルートの代わりと、導入を終えたDebianのルートを入れたeMMC。"""
    stock = Path(tempfile.mkdtemp())
    for directory, mode in {'etc/kvm': 0o755, 'etc/ssh': 0o755, 'usr': 0o755, 'data': 0o755, 'var/lib/tailscale': 0o700,
                            'root/.ssh': 0o700, 'open-nanokvm-atx/root': 0o755}.items():
        (stock / directory).mkdir(parents=True)
        (stock / directory).chmod(mode)
    stock.chmod(0o755)
    (stock / 'root').chmod(0o700)
    (stock / 'open-nanokvm-atx').chmod(0o700)
    for kind in 'ed25519', 'ecdsa', 'rsa':
        run('ssh-keygen', '-q', '-N', '', '-C', '', '-t', kind, '-f', stock / f'etc/ssh/ssh_host_{kind}_key')
    KEY.unlink(missing_ok=True)
    run('ssh-keygen', '-q', '-N', '', '-C', '', '-t', 'ed25519', '-f', KEY)
    shutil.copy(KEY.with_suffix('.pub'), stock / 'root/.ssh/authorized_keys')
    password = output('openssl', 'passwd', '-6', PASSWORD)
    (stock / 'etc/shadow').write_text(f'root:{password}:20800:0:99999:7:::\ndaemon:*:20000:0:99999:7:::\n')
    (stock / 'etc/shadow').chmod(0o640)
    (stock / 'etc/hostname').write_text('kvm-test\n')
    (stock / 'etc/localtime').symlink_to('/usr/share/zoneinfo/Asia/Tokyo')
    (stock / 'etc/kvm/cua_cfg.json').write_text('{}\n')
    (stock / 'etc/kvm/cua_cfg.json').chmod(0o644)
    (stock / 'etc/kvm/menubar').write_text('{}\n')
    (stock / 'device_key').write_text('0123456789abcdef\n')
    (stock / 'data/stock.iso').write_bytes(bytes(1 << 16))

    root = stock / 'open-nanokvm-atx/root'
    run('tar', '-C', root, '--numeric-owner', '--xattrs', '--xattrs-include=security.capability', '-xpf', 'out/root.tar.xz')
    version = (STAGE / 'version').read_text().strip()
    release = root / 'var/lib/open-nanokvm-atx/releases' / version
    shutil.copytree(STAGE, release, symlinks=True)
    program = release / 'bin/open-nanokvm-atx'
    if not program.exists():
        program.parent.mkdir(exist_ok=True)
        program.write_text('#!/bin/sh\n')
        program.chmod(0o755)
    # 残りは、導入のプログラムと同じ。最初の起動の時刻は、clock-epochの時刻から始まる
    (root / 'usr/lib/clock-epoch').touch()
    (root / 'etc/systemd/system/multi-user.target.wants/ssh.service').symlink_to('/usr/lib/systemd/system/ssh.service')

    disk.unlink(missing_ok=True)
    with open(disk, 'wb') as file:
        file.truncate(ROOTFS + ROOTFS_SIZE)
        file.seek(KERNEL + (32 << 20))
        file.write(record(version))
    boot = stock.with_suffix('.boot')
    run('mkfs.vfat', '-n', 'BOOT', '-C', boot, (ROOTFS - BOOT) >> 10, stdout=subprocess.DEVNULL)
    run('mcopy', '-i', boot, '-', '::ver', input='test\n')
    run('dd', f'if={boot}', f'of={disk}', 'bs=1M', f'seek={BOOT}', 'oflag=seek_bytes', 'conv=notrunc', 'status=none')
    # 実機のファイルシステムと同じ機能だけを使う
    features = 'none,has_journal,ext_attr,filetype,meta_bg,extent,sparse_super,large_file,uninit_bg'
    run('mke2fs', '-q', '-F', '-t', 'ext4', '-I', 256, '-O', features, '-L', 'rootfs', '-d', stock,
        '-E', f'offset={ROOTFS}', disk, f'{ROOTFS_SIZE >> 10}k')
    shutil.rmtree(stock)
    boot.unlink()


def debugfs(disk, *commands):
    """電源が切れている間に、純正のルートの中身を変える。Debianのルートは、その中の/open-nanokvm-atx/root。"""
    for command in commands:
        errors = run('debugfs', '-w', '-R', command, f'{disk}?offset={ROOTFS}', capture_output=True).stderr
        assert len(errors.splitlines()) == 1, errors  # 版だけを書く


def put(disk, path, content, mode='0100644'):
    """電源が切れている間に、ファイルを置く。"""
    Path('/tmp/put').write_text(content)
    debugfs(disk, f'write /tmp/put {path}', f'set_inode_field {path} mode {mode}')


def put_boot(disk, name, content):
    """電源が切れている間に、/bootにファイルを置く。"""
    run('mcopy', '-o', '-i', f'{disk}@@{BOOT}', '-', f'::{name}', input=content)


def lose_writes(before, log, disk):
    """急に電源を切ったeMMCにする。flushが終わる前に書いたものは、書けていたり、いなかったりする。

    logは、qemuのblklogwritesが、起動してからの書き込みを順に残したもの。
    """
    writes, flushed, position = [], 0, 512
    with open(log, 'rb') as file, open(before, 'r+b') as image:
        while True:
            file.seek(position)
            sector, count, flags, _ = struct.unpack('<4Q', file.read(32).ljust(32, b'\0'))
            position += 512
            if flags == 1:
                flushed = len(writes)
            elif flags == 0 and count == 0:
                break
            elif flags == 0:
                writes.append((sector * 512, position, count * 512))
                position += count * 512
        lost = {write for write in writes[flushed:] if random.random() < 0.5}
        for write in writes:
            if write not in lost:
                start, place, size = write
                file.seek(place)
                image.seek(start)
                image.write(file.read(size))
    before.replace(disk)


class Board:
    """電源の入った基板。withを抜けると、電源が切れる。"""

    def __init__(self, disk, name, lan=True):
        self.disk, self.before, self.writes = disk, WORK / 'before.img', WORK / 'writes.log'
        run('cp', '--reflink=auto', '--sparse=always', disk, self.before)
        self.writes.write_bytes(b'')
        self.log = WORK / f'{name}.log'
        self.qmp_socket = Path('/tmp/qmp')
        self.qmp_socket.unlink(missing_ok=True)
        tree = Path('/tmp/board.dtb')
        shutil.copy(BUILD / 'board.dtb', tree)
        run('fdtput', '-t', 's', tree, '/chosen', 'bootargs', f'{BOOTARGS} console=ttyAMA0')
        self.qemu = subprocess.Popen([
            'qemu-system-aarch64', '-M', 'virt,gic-version=2,memory-backend=ram', '-cpu', 'cortex-a53', '-smp', '3',
            '-m', '3G', '-object', f'memory-backend-file,id=ram,size=3G,mem-path={RAM},share=on',
            '-display', 'none', '-monitor', 'none', '-serial', f'file:{self.log}', '-no-reboot',
            '-qmp', f'unix:{self.qmp_socket},server=on,wait=off',
            '-kernel', BUILD / 'start.elf',
            '-device', f'loader,file={BUILD}/Image,addr=0x40200000,force-raw=on',
            '-device', f'loader,file={tree},addr=0x40001000,force-raw=on',
            '-blockdev', f'blklogwrites,node-name=disk,file.driver=file,file.filename={disk},log.driver=file,log.filename={self.writes}',
            # まとめた書き込みは、blklogwritesが扱える大きさを超えて、エラーになることがある
            '-device', 'virtio-blk-device,drive=disk,request-merging=off',
            # DHCPサーバーを兼ねたルーター(10.0.2.2)と、ほかの機器(10.0.2.3)がいるLAN
            '-netdev', ','.join(['user,id=lan'] + [f'hostfwd=tcp:127.0.0.1:{port}-{address}' for address, port in PORTS.items()]),
            '-netdev', 'hubport,id=port,hubid=0,netdev=lan', '-netdev', 'hubport,id=cable,hubid=0',
            '-device', 'virtio-net-device,netdev=cable,mac=52:54:00:00:00:01'])
        while not self.qmp_socket.exists():
            time.sleep(0.1)
        connection = socket.socket(socket.AF_UNIX)
        connection.connect(str(self.qmp_socket))
        self.qmp = connection.makefile('rw')
        self.qmp.readline()
        self.command('qmp_capabilities')
        if not lan:
            self.link('lan', False)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.qemu.poll() is None:
            self.qemu.kill()
            self.qemu.wait()
            lose_writes(self.before, self.writes, self.disk)

    def command(self, execute, **arguments):
        """qemuに命令する。"""
        self.qmp.write(json.dumps({'execute': execute, 'arguments': arguments}) + '\n')
        self.qmp.flush()
        while 'event' in (reply := json.loads(self.qmp.readline())):
            pass
        assert 'return' in reply, reply

    def press(self, seconds):
        """USRボタンを押す。押している間は0になる線の値(GPIO3の0x8c)を、fakesoc.cがRAMに置いている。"""
        with open(RAM, 'r+b', buffering=0) as ram:
            for level, wait in (0, seconds), (1 << 2, 0):
                ram.seek(0x6600108c)
                ram.write(level.to_bytes(4, 'little'))
                time.sleep(wait)

    def link(self, name, up):
        """cable: 基板のケーブルを抜き差しする。lan: ケーブルの先だけを切る。基板からは、つながって見える。"""
        self.command('set_link', name=name, up=up)

    def try_ssh(self, script, address=DHCP):
        command = SSH + ['-p', str(PORTS[address]), '-o', 'BatchMode=yes', 'bash -s']
        return subprocess.run(command, input=script, text=True, timeout=120, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT)

    def ssh(self, script, address=DHCP):
        """中でスクリプトを動かし、出力を返す。つながらなければ、何も出なかったことにせず、失敗にする。"""
        result = self.try_ssh(script, address)
        assert result.returncode != 255, f'SSHが切れた: {result.stdout}'
        return result.stdout.strip()

    def accepts(self, password, address=DHCP):
        """パスワードで入れるか。"""
        program = Path('/tmp/password')
        program.write_text(f'#!/bin/sh\necho {password}\n')
        program.chmod(0o700)
        command = SSH + ['-p', str(PORTS[address]), '-o', 'PreferredAuthentications=password', 'true']
        environment = os.environ | {'SSH_ASKPASS': str(program), 'SSH_ASKPASS_REQUIRE': 'force'}
        result = subprocess.run(command, env=environment, timeout=120, text=True, stderr=subprocess.PIPE)
        assert result.returncode == 0 or 'Permission denied' in result.stderr, f'SSHが切れた: {result.stderr}'
        return result.returncode == 0

    def wait_login(self, address=DHCP, timeout=180):
        end = time.monotonic() + timeout
        while self.try_ssh('echo ready', address).stdout != 'ready\n':
            assert self.qemu.poll() is None, '入れないまま再起動した'
            assert time.monotonic() < end, f'{address}に入れない'
            time.sleep(1)

    def restart(self, script='systemctl reboot'):
        """再起動するスクリプトを動かし、シリアルに出たものを返す。SSHは、その途中で切れる。"""
        self.try_ssh(script)
        return self.wait_reset()

    def wait_reset(self, timeout=180):
        """再起動するまで待ち、シリアルに出たものを返す。"""
        self.qemu.wait(timeout)
        return self.log.read_text(errors='replace')
