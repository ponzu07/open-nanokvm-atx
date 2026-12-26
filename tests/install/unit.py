"""試験用の本体。純正の代わりのシステムが入ったeMMCを、試験用の基板(tests/board)につなぐ。

SPL、TF-A、bootの役は、ここでする。本物のTF-Aとbootは、tests/boot/が確かめる。
"""

import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path[:0] = ['tests/board', 'tests/boot']
import board
from board import BOOTARGS, BUILD, DHCP, KEY, PORTS, RAM, SSH, STAGE, WORK, Board, debugfs, output, partitions, put, run
from spl import A_OK, B_OK, SLOT_A, STARTED, TRIAL, accepts, select, total

START = dict(partitions())
KERNELS = START['kernel'], START['kernel_b']
AREA = 32 << 20  # カーネルの区画の、後ろ半分
MARK = b'ONKA'
DTB, KERNEL = 4 << 10, 512 << 10  # リリースの置き場所の中での位置
FLAGS = 0xa2390024 - 0x40000000  # レジスターの代わりに、基板が使うメモリー
ROOTFS_SIZE = 6 << 30
VERSION = (STAGE / 'version').read_text().strip()
# カーネルに埋め込んだ版を書き換えるので、長さは変えられない
FIRST, SECOND = sorted((VERSION, f'{VERSION[:-1]}{(int(VERSION[-1]) + 1) % 10}'))
# 土台のパッケージの版は、コミットの時刻。リリースの版を使うと、1.2.3-1から1.2.3への更新で入れ替わらない
BASE = int(output('dpkg-deb', '--field', STAGE / 'base.deb', 'Version'))
ROOT = Path('out/root.tar.xz').resolve()
MISSING = 'zip'  # 最初に配ったルートにはなかったことにするパッケージ


def package(version):
    return WORK / f'repo/out/open-nanokvm-atx_{version}.tar.gz'


def make_packages():
    """基板のカーネルを入れ、版だけを変えた2つのリリース。本物と同じスクリプトで作り、試験用の鍵で署名する。"""
    repo, key = WORK / 'repo', WORK / 'key'
    shutil.rmtree(repo, ignore_errors=True)
    for directory in 'out', 'target', 'root':
        (repo / directory).mkdir(parents=True)
    (repo / 'out/root.tar.xz').symlink_to(ROOT)
    for name in 'root.tar', 'debs':
        (repo / 'target' / name).symlink_to(Path('target', name).resolve())
    status = output('tar', '-xOf', 'target/root.tar', './var/lib/dpkg/status')
    names = re.findall('(?m)^Package: (.*)$', status)
    (repo / 'root/released').write_text('\n'.join(name for name in names if name != MISSING))
    key.unlink(missing_ok=True)
    run('ssh-keygen', '-q', '-N', '', '-C', '', '-t', 'ed25519', '-f', key)

    for version in FIRST, SECOND:
        stage = repo / version
        for directory in 'bin', 'lib':
            shutil.copytree(STAGE / directory, stage / directory)
        (stage / 'version').write_text(f'{version}\n')
        (stage / 'boot').mkdir()
        shutil.copy(STAGE / 'boot/tf-a.img', stage / 'boot')
        image = (BUILD / 'Image').read_bytes()
        assert VERSION.encode() in image, 'カーネルが、このリリースのものではない'
        (repo / f'Image-{version}').write_bytes(image.replace(VERSION.encode(), version.encode()))
        run('target/release/bootimg', repo / f'Image-{version}', stage / 'boot/kernel.img')
        run('target/release/bootimg', BUILD / 'board.dtb', stage / 'boot/dtb.img')
        base = repo / 'base'
        run('dpkg-deb', '-R', STAGE / 'base.deb', base)
        control = base / 'DEBIAN/control'
        control.write_text(re.sub('(?m)^Version: .*$', f'Version: {BASE + (version == SECOND)}', control.read_text()))
        run('dpkg-deb', '--root-owner-group', '-b', base, stage / 'base.deb', stdout=subprocess.DEVNULL)
        shutil.rmtree(base)
        # サーバーの代わりに、応答だけをするもの
        units = stage / 'systemd/system/multi-user.target.wants'
        units.mkdir(parents=True)
        (units.parent / 'server.service').write_text(
            '[Service]\nExecStart=python3 -m http.server -d /run 80\n')
        (units / 'server.service').symlink_to('../server.service')
        run('sh', '-eu', Path('build/release.sh').resolve(), cwd=repo,
            env=os.environ | {'stage': str(stage.resolve()), 'SOURCE_DATE_EPOCH': '0'})
        run('ssh-keygen', '-q', '-Y', 'sign', '-n', 'open-nanokvm-atx', '-f', key, package(version))
        with open(package(version), 'ab') as file:
            file.write(Path(f'{package(version)}.sig').read_bytes())


def make_stock():
    """純正のシステムの代わり。Debianのルートから、土台のパッケージだけを除いたもの。"""
    stock = Path(tempfile.mkdtemp())
    run('tar', '-C', stock, '--numeric-owner', '-xpf', 'target/root.tar')
    for name in (stock / 'var/lib/dpkg/info/open-nanokvm-atx.list').read_text().splitlines():
        path = stock / name[1:]
        if path.is_symlink() or path.is_file():
            path.unlink()
    # 土台のパッケージが受け持っていた、ネットワークとウォッチドッグ
    (stock / 'etc/systemd/network/eth0.network').write_text('[Match]\nName=eth0\n[Network]\nDHCP=yes\n')
    (stock / 'etc/systemd/system.conf').write_text('[Manager]\nRuntimeWatchdogSec=30\n')
    for name in 'ssh.service', 'systemd-networkd.service':
        (stock / f'etc/systemd/system/multi-user.target.wants/{name}').symlink_to(f'/usr/lib/systemd/system/{name}')
    return stock


def stock_image(name, size):
    """印のないイメージ。SPLが受け入れ、導入のプログラムは純正のものとみなす。"""
    data = hashlib.shake_128(name.encode()).digest(size)
    words = [0, 0x55543322, 0x0054fafe, size, 0, total(data)] + [0] * 250
    words[0] = sum(words[2:]) & 0xffffffff
    return struct.pack('<256I', *words) + data


def make_disk(disk, stock):
    """純正のシステムだけが入ったeMMC。"""
    run('ssh-keygen', '-A', '-f', stock, stdout=subprocess.DEVNULL)
    KEY.unlink(missing_ok=True)
    run('ssh-keygen', '-q', '-N', '', '-C', '', '-t', 'ed25519', '-f', KEY)
    for directory, mode in {'etc/kvm': 0o755, 'data': 0o755, 'var/lib/tailscale': 0o700, 'root/.ssh': 0o700,
                            'files': 0o755}.items():
        (stock / directory).mkdir(parents=True, exist_ok=True)
        (stock / directory).chmod(mode)
    shutil.copy(KEY.with_suffix('.pub'), stock / 'root/.ssh/authorized_keys')
    (stock / 'etc/hostname').write_text('kvm-test\n')
    (stock / 'device_key').write_text('0123456789abcdef\n')
    for file in ROOT, package(FIRST), package(SECOND), STAGE / 'bin/open-nanokvm-atx':
        shutil.copy(file, stock / 'files')
    stock.chmod(0o755)

    disk.unlink(missing_ok=True)
    with open(disk, 'wb') as file:
        file.truncate(START['rootfs'] + ROOTFS_SIZE)
        for name, size in {'atf': 60_000, 'uboot': 700_000, 'optee': 300_000, 'dtb': 40_000, 'kernel': 9_000_000}.items():
            for partition in name, f'{name}_b':
                file.seek(START[partition])
                file.write(stock_image(name, size))
    boot = WORK / 'boot.img'
    boot.unlink(missing_ok=True)
    run('mkfs.vfat', '-n', 'BOOT', '-C', boot, (START['rootfs'] - START['boot']) >> 10, stdout=subprocess.DEVNULL)
    run('dd', f'if={boot}', f'of={disk}', 'bs=1M', f"seek={START['boot']}", 'oflag=seek_bytes', 'conv=notrunc', 'status=none')
    boot.unlink()
    # 実機のファイルシステムと同じ機能だけを使う
    features = 'none,has_journal,ext_attr,filetype,meta_bg,extent,sparse_super,large_file,uninit_bg'
    run('mke2fs', '-q', '-F', '-t', 'ext4', '-I', 256, '-O', features, '-L', 'rootfs', '-d', stock,
        '-E', f"offset={START['rootfs']}", disk, f'{ROOTFS_SIZE >> 10}k')
    shutil.rmtree(stock)


def read_record(sector):
    """リリースの記録の、番号と版。crates/layoutと同じ。"""
    words = struct.unpack('<128I', sector)
    mixed = 1
    for word in words[2:]:
        mixed = ((mixed << 1 | mixed >> 31) & 0xffffffff) ^ word
    if sector[:4] != MARK or words[1] != mixed:
        return None
    return words[2], sector[12:76].rstrip(b'\0').decode()


class Unit:
    """電源の入った本体。"""

    def __init__(self, disk, name):
        self.disk, self.name, self.turn, self.board = disk, name, 0, None
        self.power_on()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.board.__exit__()

    def read(self, start, size):
        with open(self.disk, 'rb') as file:
            file.seek(start)
            return file.read(size)

    def boot_partitions(self):
        """起動に使う区画の中身。"""
        return hashlib.sha256(self.read(START['atf'], START['boot'] - START['atf'])).hexdigest()

    def choose(self):
        """1回のリセットで起動するもの。もう一度リセットするならない。"""
        slot, self.flags = select(self.flags)
        tf_a = self.read((START['atf'], START['atf_b'])[slot], 256 << 10)
        assert accepts(tf_a), '何も起動しない'
        ok = (A_OK, B_OK)[slot]
        if tf_a[956:960] != MARK:
            self.flags |= ok  # 純正は、起動し終えると印を付ける
            return 'stock'
        trial = self.flags & TRIAL
        if trial:
            self.flags = self.flags & ~TRIAL | (A_OK if self.flags & SLOT_A else 0)
        self.flags |= STARTED
        records = {read_record(self.read(start + AREA, 512)): start + AREA for start in KERNELS}
        records.pop(None, None)
        if not records:
            return None
        version = sorted(records)[0 if trial else -1][1]
        [area] = [start for record, start in records.items() if record[1] == version]
        # 展開はしない。書いてあるものがパッケージのものと同じなら、その元のものを起動する
        for name, offset in ('dtb', DTB), ('kernel', KERNEL):
            image = (WORK / f'repo/{version}/boot/{name}.img').read_bytes()
            assert self.read(area + offset, len(image)) == image, f'{version}の{name}が違う'
        return version

    def start(self):
        self.running = next(filter(None, (self.choose() for _ in range(4))))
        self.turn += 1
        print(f'   {self.running}を起動する({self.flags:#x})', flush=True)
        if not RAM.exists():
            with open(RAM, 'wb') as file:
                file.truncate(3 << 30)
        with open(RAM, 'r+b') as file:
            file.seek(FLAGS)
            file.write(struct.pack('<I', self.flags))

        # board.pyは、このディレクトリのカーネルとデバイスツリーを起動する
        board.BUILD = Path('/tmp/start')
        shutil.rmtree(board.BUILD, ignore_errors=True)
        board.BUILD.mkdir()
        shutil.copy(BUILD / 'start.elf', board.BUILD)
        shutil.copy(BUILD / 'board.dtb', board.BUILD)
        if self.running == 'stock':
            image = BUILD / 'Image-stock'
            board.BOOTARGS = f'{BOOTARGS} root=/dev/mmcblk0p17 rw rootwait rdinit=/none'
            # 純正のカーネルは、前の起動のログに触らない
            run('fdtput', '-t', 's', board.BUILD / 'board.dtb', '/reserved-memory/ramoops@480d8000', 'compatible', 'none')
        else:
            image, board.BOOTARGS = WORK / f'repo/Image-{self.running}', BOOTARGS
        (board.BUILD / 'Image').symlink_to(image.resolve())
        self.board = Board(self.disk, f'{self.name}-{self.turn:02}-{self.running}')
        self.board.wait_login(timeout=400)
        return self.running

    def ssh(self, script):
        command = SSH + ['-p', str(PORTS[DHCP]), '-o', 'BatchMode=yes', '-o', 'ServerAliveInterval=15', 'bash -s']
        return subprocess.run(command, input=script, text=True, timeout=1200, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT).stdout.strip()

    def reset(self):
        """基板が自分でリセットするのを待つ。起動したものを返す。"""
        self.board.wait_reset(300)
        with open(RAM, 'rb') as file:
            file.seek(FLAGS)
            [self.flags] = struct.unpack('<I', file.read(4))
        return self.start()

    def power_on(self):
        """電源を、切ってから入れる。起動したものを返す。"""
        if self.board:
            self.board.__exit__()
        RAM.unlink(missing_ok=True)
        self.flags = 0
        return self.start()

    def status(self):
        return json.loads(self.ssh('open-nanokvm-atx status --json'))
