"""公式のサーバーと本物のlibkvmまで通して、映像と音声がページに届くかを確かめる項目。"""

import json
import math
import signal
import subprocess
import threading
import time
import urllib.parse
import urllib.request
from collections import namedtuple
from pathlib import Path

from board import DELTA, KEYFRAME, Answer, Board, about, delay, longest_gap, near, programs, rate, within

# 左右の音の大きさと位相
Sound = namedtuple("Sound", "time left left_phase right right_phase")

CONFIG = """
proto: http
port: {http: 80, https: 443}
logger: {level: info, file: stdout}
authentication: disable
stun: disable
"""


class ServedBoard(Board):
    """公式のサーバーが動いている本体の代わり。サーバーは決まった場所を見るので、同時に1つしか動かせない。"""

    def __init__(self):
        super().__init__("/run/kvm")
        self.play(48000)
        self.pages = []
        Path("/etc/kvm").mkdir(exist_ok=True)
        Path("/etc/kvm/server.yaml").write_text(CONFIG)
        self.server = subprocess.Popen(
            [programs / "NanoKVM-Server"], stdin=subprocess.DEVNULL, stdout=self.log_file, stderr=self.log_file)
        within(5, lambda: "Starting HTTP server" in self.log())

    def play(self, frequency):
        """PCが、この周波数の音声を送る。Noneなら、音声のカードがない。"""
        path = self.directory / "sound"
        path.unlink(missing_ok=True) if frequency is None else path.write_text(str(frequency))

    def open(self, mode):
        self.pages.append(Page(mode, self.log_file))
        return self.pages[-1]

    def ask(self, path, **values):
        """サーバーに設定を伝えるか、何も渡さずに聞き、答えの中身を返す。"""
        body = urllib.parse.urlencode(values).encode() or None
        with urllib.request.urlopen(f"http://127.0.0.1/api/{path}", body, timeout=5) as response:
            answer = json.load(response)
        assert answer["code"] == 0, (path, values, answer)
        return answer["data"]

    def stop(self):
        start = time.monotonic()
        self.server.terminate()
        try:
            assert self.server.wait(5) == 0
            assert time.monotonic() - start < 2, "the server ended too late"
        finally:
            self.server.kill()
            for page in self.pages:
                page.close()
            super().stop()


class Page:
    """viewer.goで見ている人。"""

    def __init__(self, mode, log_file):
        self.pictures, self.states, self.sounds = [], [], []
        self.process = subprocess.Popen(
            [programs / "viewer", mode], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log_file, text=True)
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.process.stdout:
            kind, text = line.split(" ", 1)
            now = time.monotonic()
            if kind == "picture":
                picture = json.loads(text)
                kind = KEYFRAME if picture.get("key", True) else DELTA
                size = picture["width"], picture["height"]
                self.pictures.append(Answer(now, kind, size, text.encode()))
            elif kind == "status":
                self.states.append(int(text))
            else:
                self.sounds.append(Sound(now, *map(float, text.split())))

    def next(self, seconds=5):
        """これから届く、最初のフレーム。"""
        start = len(self.pictures)
        within(seconds, lambda: len(self.pictures) > start)
        return self.pictures[start]

    def watch(self, seconds):
        start = len(self.pictures)
        time.sleep(seconds)
        return self.pictures[start:]

    def listen(self, seconds):
        start = len(self.sounds)
        time.sleep(seconds)
        return self.sounds[start:]

    def close(self):
        self.process.kill()
        self.process.wait()


def is_fluent(answers, frames=60):
    """1枚も重ならずに、この枚数が、遅れずに届いている。"""
    numbers = [about(answer)["number"] for answer in answers]
    assert numbers == sorted(set(numbers)), "the same frame twice, or an old one"
    near(rate(answers), frames)
    assert delay(answers) < 15, delay(answers)


def is_clear(sounds):
    """左右の音が、混ざらず、途切れずに届いている。"""
    assert sounds
    near(len(sounds) / (sounds[-1].time - sounds[0].time), 50, 0.03)
    for size, phase in (("left", "left_phase"), ("right", "right_phase")):
        first = getattr(sounds[0], phase)
        for heard in sounds:
            near(getattr(heard, size), 8000)
            jump = math.remainder(getattr(heard, phase) - first, math.tau)
            assert abs(jump) < 0.1, f"{size}: {jump}"


def every_mode(board):
    """5つの形式のどれに変えても、映像がすぐに出て、入力と同じ枚数が遅れずに届く"""
    before = None
    for mode, codec in (
        ("h264-webrtc", "H264"), ("h265-webrtc", "H265"), ("h264-direct", "H264"),
        ("mjpeg", "JPEG"), ("h265-direct", "H265"), ("h264-webrtc", "H264")):
        page = board.open(mode)
        first = page.next()
        assert first.kind == KEYFRAME and first.size == (1920, 1080), first
        wanted = {"quality": 80} if codec == "JPEG" else {"bitrate": 8_000_000, "fps": 60, "gop": 50, "vbr": True}
        wanted["codec"] = codec
        assert wanted.items() <= about(first).items(), first
        page.watch(2)
        is_fluent(page.pictures)
        if before:
            assert not before.watch(0.5), "the old mode goes on"
        before = page
    # 最初の人は、ほかの形式で見られている間だけ、映像がないと知らされる
    assert board.pages[0].states == [1, -4, 1], board.pages[0].states
    assert "in use" not in board.log(), board.log()


def fast_input(board):
    """144Hzの入力でも、サーバーの上限の、1秒に120枚が届く"""
    board.switch(1920, 1080, 144)
    page = board.open("h264-webrtc")
    page.next()
    page.watch(0.5)
    is_fluent(page.watch(2), 120)


def settings(board):
    """設定は映像を止めずに届き、形式を変えても、映像プログラムが起動し直しても残る"""
    page = board.open("h264-direct")
    page.next()
    board.ask("stream/quality", quality=3000)
    board.ask("stream/quality", quality=60)
    board.ask("stream/fps", fps=30)
    board.ask("stream/gop", gop=100)
    board.ask("stream/rate-control", mode="cbr")
    page.watch(0.2)
    answers = page.watch(2)
    wanted = {"bitrate": 3_000_000, "fps": 30, "gop": 100, "vbr": False}
    assert wanted.items() <= about(answers[0]).items(), answers[0]
    is_fluent(answers, 30)
    assert KEYFRAME not in {answer.kind for answer in page.pictures[1:]}
    assert longest_gap(page.pictures) < 0.2, longest_gap(page.pictures)

    board.process.kill()
    page.watch(0.1)  # 終わる前に送られたフレームが、まだ届くことがある
    answer = page.next()
    assert answer.kind == KEYFRAME and wanted.items() <= about(answer).items(), answer
    assert wanted.items() <= about(board.open("h265-direct").next()).items()
    assert about(board.open("mjpeg").next())["quality"] == 60


def two_pages(board):
    """2人で見ても、2人とも全部のフレームを受け取る"""
    first = board.open("h264-webrtc")
    first.next()
    second = board.open("h264-webrtc")
    assert second.next().kind == KEYFRAME
    second.watch(2)
    is_fluent(first.pictures)
    is_fluent(second.pictures)
    second.close()
    assert longest_gap(first.watch(1)) < 0.2
    # 2人とも帰ると、取り込みが止まる
    first.close()
    within(5, lambda: "capture: close" in board.log())


def broken_picture(board):
    """壊れた映像を受け取ったページが頼めば、キーフレームがすぐに届く"""
    for mode in ("h264-webrtc", "h265-webrtc"):
        page = board.open(mode)
        page.next()
        page.watch(1)
        assert KEYFRAME not in {answer.kind for answer in page.watch(1)}
        page.process.stdin.write("\n")
        page.process.stdin.flush()
        assert KEYFRAME in {answer.kind for answer in page.watch(0.2)}


def no_signal(board):
    """信号が途切れたことと、フレームが来ないことがページに伝わり、戻れば映像も戻る"""
    page = board.open("h264-webrtc")
    page.next()
    board.switch(0, 0, 0)
    within(1, lambda: page.states == [1, -1])
    time.sleep(1)
    board.switch(1280, 720, 60)
    answer = page.next()
    assert answer.kind == KEYFRAME and answer.size == (1280, 720), answer

    (board.directory / "no-frames").touch()
    # サーバーは、3秒待ってからつなぎ直す
    within(8, lambda: "resetting the encoder" in board.log())
    (board.directory / "no-frames").unlink()
    assert page.next(3).kind == KEYFRAME
    assert page.states == [1, -1, 1, -2, 1], page.states
    assert "libkvm: no frames" in board.log(), board.log()


def program_stops(board):
    """映像プログラムが終わっても、応答しなくても、いなくても、戻れば映像も戻る"""
    page = board.open("h264-webrtc")
    page.next()
    board.process.kill()
    page.watch(0.1)
    assert page.next().kind == KEYFRAME
    for seconds in (1, 5):
        board.process.send_signal(signal.SIGSTOP)
        time.sleep(seconds)
        assert not page.watch(0.5)
        board.process.send_signal(signal.SIGCONT)
        page.next()
        page.watch(0.5)
        is_fluent(page.watch(1))
    waiting = board.directory / "video.sock"
    waiting.rename(board.directory / "hidden")
    board.process.kill()
    within(1, lambda: page.states[-1] == -1)
    time.sleep(3)
    (board.directory / "hidden").rename(waiting)
    assert page.next().kind == KEYFRAME
    # サーバーは、映像プログラムが応答しなくても終わる
    board.process.send_signal(signal.SIGSTOP)


def capture_switch(board):
    """省電力で止まっているだけなら、取り込みは「入」と出る。その間に切れば、見る人が来ても入らない"""
    (board.directory / "low-power").touch()
    within(13, lambda: board.read("power") == "off")
    assert board.ask("vm/hdmi/capture") == {"enabled": True}
    board.ask("vm/hdmi/capture", enabled="false")
    assert board.ask("vm/hdmi/capture") == {"enabled": False}
    page = board.open("h264-webrtc")
    within(5, lambda: page.states == [-1])
    time.sleep(1)
    assert board.read("power") == "off" and not page.pictures
    board.ask("vm/hdmi/capture", enabled="true")
    assert page.next().kind == KEYFRAME


def screenshot(board):
    """AIが頼む画面は、見ている人がいてもいなくても撮れる"""
    for _ in range(2):
        shot = board.open("snapshot")
        picture = about(shot.next())
        assert shot.states == [0] and picture["codec"] == "JPEG" and picture["quality"] == 70, picture
        page = board.open("h264-direct")
        page.next()
    is_fluent(page.watch(1))


def sound(board):
    """音声が途切れずに届き、映像が途切れても続く"""
    for mode in ("h264-webrtc", "h265-webrtc"):
        page = board.open(mode)
        within(5, lambda: page.sounds)
        # 途中から聞き始めると、最初の数個は小さい
        page.listen(0.5)
        is_clear(page.listen(3))
        is_fluent(page.pictures)
    board.switch(0, 0, 0)
    is_clear(page.listen(3))
    board.process.kill()
    is_clear(page.listen(3))


def other_sound(board):
    """48kHzでない音声は送らない。鳴り出してからは、音が止まっても、パケットは途切れない"""
    board.play(44100)
    page = board.open("h264-webrtc")
    page.next()
    page.listen(1)
    assert not page.sounds and "44kHz" in board.log(), board.log()
    for other in (44100, 0):
        board.play(48000)
        page.listen(1)
        is_clear(page.listen(1))
        board.play(other)
        page.listen(0.5)
        silence = page.listen(2)
        near(len(silence), 100)
        assert max(max(heard.left, heard.right) for heard in silence) < 10, silence
    board.play(None)
    page.listen(0.5)
    assert not page.listen(1)
    board.play(48000)
    page.listen(1)
    is_clear(page.listen(2))
    is_fluent(page.watch(1))


CHECKS = [
    every_mode, fast_input, settings, two_pages, broken_picture, no_signal, program_stops, capture_switch,
    screenshot, sound, other_sound,
]
