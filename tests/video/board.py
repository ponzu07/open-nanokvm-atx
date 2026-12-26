"""systemd、取り込みチップ、映像プログラムを使う相手の代わりと、確かめるための道具。"""

import json
import os
import shutil
import socket
import statistics
import struct
import subprocess
import sys
import threading
import time
from collections import namedtuple
from fcntl import F_DUPFD_CLOEXEC, fcntl
from pathlib import Path

# crates/common/src/video.rsの値
JPEG, H264, H265 = range(3)
CODEC, NEXT, KEY, BITRATE, QUALITY, FPS, GOP, RATE_CONTROL, STATUS = range(9)
DELTA, KEYFRAME, NO_SIGNAL, FAILED, STATUS_ANSWER = range(5)

Answer = namedtuple("Answer", "time kind size data")
Status = namedtuple("Status", "viewers codec quality fps bitrate")

# run.shが組み立てたプログラムのあるディレクトリー
programs = Path(sys.argv[1]).resolve()


class Board:
    """1つのディレクトリーの中の、本体の代わり。"""

    def __init__(self, directory, mode=(1920, 1080, 60)):
        self.directory = Path(directory)
        self.directory.mkdir()
        self.mode = mode
        self.wake = 0.3  # 取り込みチップが、電源を入れてから映像を見つけるまでの秒数
        self.restarts = 0  # 動いているチップの電源を入れ直した回数
        self.starts = 0
        self.alive = 0  # systemdに届いた知らせの数
        self.running = True
        (self.directory / "lt6911_info").mkdir()
        self.drive("power", "on")
        self.show("new res" if mode[0] else "disappear")
        self.listeners = [self.listen("video.sock"), self.listen("vin_snapshot.sock")]
        self.notify = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.notify.bind(str(self.directory / "notify"))
        self.log_file = open(self.directory / "log", "ab")
        self.start()
        for work in (self.bridge, self.systemd):
            threading.Thread(target=work, daemon=True).start()

    def listen(self, name):
        listener = socket.socket(socket.AF_UNIX)
        listener.bind(str(self.directory / name))
        listener.listen(64)
        return listener

    def drive(self, name, text):
        """ドライバーのファイルを、読み手に途中を見せずに書き換える。"""
        path = self.directory / "lt6911_info" / name
        path.with_suffix(".new").write_text(f"{text}\n")
        path.with_suffix(".new").rename(path)

    def read(self, name):
        return (self.directory / "lt6911_info" / name).read_text().strip()

    def show(self, status):
        visible = self.mode if status in ("new res", "stable") else (0, 0, 0)
        for name, value in zip(("width", "height", "fps"), visible):
            self.drive(name, value)
        self.drive("status", status)

    def switch(self, *mode):
        self.mode = mode
        self.show("new res" if mode[0] else "disappear")

    def bridge(self):
        """取り込みチップのドライバーの代わり。"""
        power = self.directory / "lt6911_info" / "power"
        written, on, back = power.stat().st_mtime_ns, True, None
        while self.running:
            time.sleep(0.005)
            if self.read("status") == "ok":
                self.drive("status", "stable")
            if back and time.monotonic() > back:
                back = None
                self.show("new res" if self.mode[0] else "unknown")
            if power.stat().st_mtime_ns != written and self.read("power"):
                written = power.stat().st_mtime_ns
                was, on = on, self.read("power") == "on"
                # 切ると消え、入れても、映像を見つけるまではそのまま
                self.show("disappear")
                self.restarts += was and on
                back = time.monotonic() + self.wake if on else None

    def start(self):
        def pass_sockets():
            # 3と4には、もう片方のソケットがあるかもしれない。先に、10から上の空いている番号へ写す
            copies = [fcntl(listener, F_DUPFD_CLOEXEC, 10) for listener in self.listeners]
            for number, copy in enumerate(copies):
                os.dup2(copy, 3 + number)

        environment = {"LISTEN_FDS": "2", "NOTIFY_SOCKET": str(self.directory / "notify")}
        self.process = subprocess.Popen(
            [programs / "nanokvm-video"], cwd=self.directory, env=environment, preexec_fn=pass_sockets,
            close_fds=False, stdin=subprocess.DEVNULL, stdout=self.log_file, stderr=self.log_file)
        self.starts += 1

    def systemd(self):
        self.notify.settimeout(0.1)
        while self.running:
            try:
                self.alive += self.notify.recv(100) == b"WATCHDOG=1"
            except TimeoutError:
                pass
            if self.running and self.process.poll() is not None:
                time.sleep(0.1)
                self.start()

    def log(self):
        return (self.directory / "log").read_text()

    def stop(self):
        self.running = False
        time.sleep(0.2)
        self.process.kill()
        self.process.wait()
        shutil.rmtree(self.directory)


class Client:
    def __init__(self, board, codec=None, **settings):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(5)
        self.socket.connect(str(board.directory / "video.sock"))
        if codec is not None:
            self.send(CODEC, codec)
        for name, value in settings.items():
            self.send(globals()[name], value)

    def send(self, command, value=0):
        self.socket.sendall(struct.pack("<BBH", command, 0, value))

    def receive(self):
        length, kind, width, height = struct.unpack("<IIHH", self.read(12))
        data = self.read(length)
        return Answer(time.monotonic(), kind, (width, height), data)

    def read(self, size):
        data = bytearray()
        while len(data) < size:
            part = self.socket.recv(size - len(data))
            if not part:
                raise EOFError
            data += part
        return bytes(data)

    def next(self):
        self.send(NEXT)
        return self.receive()

    def picture(self, seconds=2):
        """映像が出るまで頼み続け、最初のフレームを返す。"""
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            answer = self.next()
            if answer.kind in (DELTA, KEYFRAME):
                return answer
        raise AssertionError(f"no picture in {seconds} s, last answer: {answer}")

    def watch(self, seconds):
        answers, end = [], time.monotonic() + seconds
        while time.monotonic() < end:
            answers.append(self.next())
        return answers

    def status(self):
        self.send(STATUS)
        answer = self.receive()
        assert answer.kind == STATUS_ANSWER, answer
        return Status(*struct.unpack("<BBBxHH", answer.data))

    def close(self):
        self.socket.close()


def about(answer):
    """vc8000e.rsが作ったフレームの中の、JSONの1行。"""
    return json.loads(answer.data[answer.data.index(b"{"):])


def delay(answers):
    """フレームが届いてから、相手が受け取るまでの時間(ms)。"""
    return statistics.median(answer.time * 1000 - about(answer)["time"] / 1000 for answer in answers)


def rate(answers):
    frames = [answer for answer in answers if answer.kind in (DELTA, KEYFRAME)]
    return (len(frames) - 1) / (frames[-1].time - frames[0].time)


def longest_gap(answers):
    times = [answer.time for answer in answers]
    return max(b - a for a, b in zip(times, times[1:]))


def near(value, wanted, part=0.1):
    assert abs(value - wanted) <= wanted * part, f"{value:.1f}, wanted {wanted}"


def within(seconds, condition):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if condition():
            return
        time.sleep(0.02)
    raise AssertionError(f"not within {seconds} s")
