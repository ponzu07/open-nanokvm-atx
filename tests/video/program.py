"""映像プログラムだけを動かして、crates/common/src/video.rsの約束どおりに動くかを確かめる項目。"""

import json
import random
import re
import socket
import time
from concurrent.futures import ThreadPoolExecutor

from board import (
    BITRATE, DELTA, FAILED, FPS, H264, H265, JPEG, KEY, KEYFRAME, NEXT, NO_SIGNAL, STATUS, Client, Status,
    about, delay, longest_gap, near, rate, within)

pool = ThreadPoolExecutor(64)


def snapshot(board, text=None, **request):
    """見出しと、JPEGの代わりの中身と、かかった秒数を返す。"""
    if text is None:
        text = json.dumps({"version": 1, "cmd": "capture_fresh", **request}) + "\n"
    start = time.monotonic()
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(5)
        client.connect(str(board.directory / "vin_snapshot.sock"))
        client.sendall(text if isinstance(text, bytes) else text.encode())
        answer = b"".join(iter(lambda: client.recv(1 << 20), b""))
    header, data = answer.split(b"\n", 1)
    header = json.loads(header)
    assert header["size"] == len(data), header
    return header, data, time.monotonic() - start


def h264(board):
    """設定が全部エンコーダーまで届き、入力と同じ枚数が出る"""
    client = Client(board, H264, BITRATE=5000, GOP=50, RATE_CONTROL=1)
    answers = client.watch(2)
    assert [answer.kind for answer in answers[:3]] == [KEYFRAME, DELTA, DELTA]
    assert answers[0].size == (1920, 1080)
    first = about(answers[0])
    wanted = {"codec": "H264", "bitrate": 5_000_000, "gop": 50, "vbr": True, "fps": 60}
    assert wanted.items() <= first.items(), first
    near(rate(answers), 60)
    numbers = [about(answer)["number"] for answer in answers]
    assert numbers == sorted(set(numbers)), "the same frame twice"

    client.send(KEY)
    assert client.next().kind == KEYFRAME
    client.send(BITRATE, 1000)
    client.send(FPS, 30)
    answers = client.watch(2)
    assert (about(answers[-1])["bitrate"], about(answers[-1])["fps"]) == (1_000_000, 30)
    near(rate(answers), 30)
    # 1度に2件頼むと、2件とも届く
    client.send(NEXT)
    client.send(NEXT)
    assert client.receive().kind == client.receive().kind == DELTA


def both_cores(board):
    """H.264とJPEGの2つの画質を同時に配っても、H.264は遅くならない"""
    board.switch(2560, 1440, 60)
    clients = [Client(board, H264), Client(board, JPEG, QUALITY=80), Client(board, JPEG, QUALITY=50)]
    for client in clients:
        client.picture()
    h264, good, bad = pool.map(lambda client: client.watch(3), clients)
    near(rate(h264), 60)
    near(rate(good) + rate(bad), 60)
    near(rate(good), 30, 0.2)
    numbers = [{about(answer)["number"] for answer in answers} for answers in (good, bad)]
    assert numbers[0].isdisjoint(numbers[1]), "two qualities of the same frame"
    assert {about(answer)["quality"] for answer in good} == {80}
    assert {about(answer)["quality"] for answer in bad} == {50}
    # H.264には6.8ms、JPEGには10.7msかかる。H.264は、JPEGが終わるのを待たない
    assert 6.8 < delay(h264) < 10 < delay(good), (delay(h264), delay(good))


def one_h264(board):
    """H.264かH.265を受け取れるのは1つだけで、使わなくなれば次の相手に渡る"""
    first, second = Client(board, H264), Client(board, H265)
    assert first.next().kind == KEYFRAME
    answer = second.next()
    assert (answer.kind, answer.data) == (FAILED, b"the video encoder is in use"), answer
    assert first.next().kind == DELTA
    first.close()
    answer = second.picture()
    assert answer.kind == KEYFRAME and about(answer)["codec"] == "H265"
    third = Client(board, H264)
    answer = third.picture(5)
    assert answer.kind == KEYFRAME and third.next().kind == DELTA
    assert second.next().kind == FAILED


def status(board):
    """様子を聞くだけでは取り込みが始まらず、見ている人がいなくなっても最後の設定が残る"""
    display = Client(board)
    assert display.status() == Status(0, 0, 0, 0, 0)
    time.sleep(1.5)
    assert "open" not in board.log(), board.log()
    viewer = Client(board, H264, BITRATE=3000)
    watching = pool.submit(viewer.watch, 2)
    time.sleep(1.5)
    now = display.status()
    assert now._replace(fps=0) == Status(1, H264, 80, 0, 3000), now
    near(now.fps, 60)
    watching.result()
    viewer.close()
    time.sleep(1.1)
    assert display.status() == Status(0, H264, 80, 0, 3000)
    within(4, lambda: "capture: close" in board.log())


def nonsense(board):
    """でたらめを送ってくる相手がいても、ほかの相手の映像は続く"""
    viewer = Client(board, H264)
    viewer.picture()
    watching = pool.submit(viewer.watch, 4)
    for bad in (b"\x03\0\0\0", b"\1\0\0\0", b"\0\0\3\0", b"\x09\0\0\0", b"abc", b"\0\0\0\0\0\0\1\0"):
        client = Client(board)
        client.socket.sendall(bad)
        assert client.socket.recv(1) == b"", bad
    for text, code in (
        ("hello\n", -3), ('{"version":2,"cmd":"capture_fresh"}\n', -4),
        ('{"version":1,"cmd":"get_latest"}\n', -2), ("x" * 20000, -4), (b"\xff\xfe\n", -3)):
        assert snapshot(board, text)[0]["ret_code"] == code, text
    choice = random.Random(1)
    for _ in range(300):
        path = choice.choice(("video.sock", "vin_snapshot.sock"))
        with socket.socket(socket.AF_UNIX) as client:
            client.connect(str(board.directory / path))
            client.sendall(choice.randbytes(choice.randrange(1, 5000)))
    near(rate(watching.result()), 60)
    assert board.starts == 1


def slow_reader(board):
    """受け取らない相手がいても、ほかの相手の映像は続き、受け取ればその続きから進む"""
    slow, viewer = Client(board, JPEG), Client(board, H264)
    slow.picture()
    slow.send(NEXT)
    near(rate(viewer.watch(2)), 60)
    assert about(slow.receive())["codec"] == "JPEG"
    slow.picture()
    # 答えを1つも受け取らずに頼み続ける
    for _ in range(1000):
        slow.send(STATUS)
    near(rate(viewer.watch(1)), 60)


def many_clients(board):
    """つなぎっぱなしの相手が増えても、ほかの相手の映像は続く"""
    viewer = Client(board, H264)
    viewer.picture()
    idle = [Client(board) for _ in range(100)]
    assert idle[-1].socket.recv(1) == b"", "no limit"
    near(rate(viewer.watch(1)), 60)
    for client in idle:
        client.close()
    time.sleep(0.2)
    assert Client(board, JPEG).picture().kind == KEYFRAME
    assert board.starts == 1


def snapshots(board):
    """見ている人がいなくても、頼んだ後の画面が1枚撮れる"""
    for _ in range(3):
        asked = time.monotonic()
        header, data, seconds = snapshot(board, quality=70)
        assert header["ok"] and (header["width"], header["height"]) == (1920, 1080), header
        about_picture = json.loads(data)
        assert about_picture["quality"] == 70
        assert about_picture["time"] / 1e6 > asked + 1 / 60, "taken before the request"
        assert seconds < 0.5, seconds
    qualities = [10, 20, 30, 40, 50, 60, 70, 80]
    for quality, (header, data, _) in zip(qualities, pool.map(lambda q: snapshot(board, quality=q), qualities)):
        assert header["ok"] and json.loads(data)["quality"] == quality
    board.switch(0, 0, 0)
    within(1, lambda: board.log().endswith("no signal\n") or not snapshot(board, timeout_ms=100)[0]["ok"])
    header, _, seconds = snapshot(board, timeout_ms=300)
    assert (header["ret_code"], header["message"]) == (-13, "no signal"), header
    assert 0.3 <= seconds < 0.5, seconds


def signals(board):
    """映像がないことを伝え、出れば出し、大きさが変われば開き直す"""
    client = Client(board, H264)
    answer = client.next()
    assert (answer.kind, answer.size, answer.data) == (NO_SIGNAL, (0, 0), b""), answer
    assert not [name for name in ("video-core", "capture") if f"{name}: open" in board.log()]
    board.switch(1920, 1080, 60)
    client.picture(1)
    within(1, lambda: board.read("status") == "stable")
    # 測ったリフレッシュレートは揺れる
    board.switch(1920, 1080, 59)
    client.watch(1)
    assert board.log().count("capture: open") == 1
    board.switch(1366, 768, 75)
    answers = client.watch(1.5)
    new = [answer for answer in answers if answer.size == (1366, 768)]
    assert new[0].kind == KEYFRAME, new[0]
    near(rate(new), 75)
    board.switch(0, 0, 0)
    assert client.watch(1)[-1].kind == NO_SIGNAL
    lines = re.findall(r"^\d.*Hz|^no signal", board.log(), re.M)
    assert lines == ["no signal", "1920x1080 60Hz", "1366x768 75Hz", "no signal"], lines


def frames_stop(board):
    """信号があるのにフレームが来なければ理由を答え、来れば戻る"""
    client = Client(board, H264)
    client.picture()
    (board.directory / "no-frames").touch()
    answers = client.watch(3)
    assert {answer.data for answer in answers if answer.kind == FAILED} == {b"no frames"}
    assert NO_SIGNAL not in {answer.kind for answer in answers}
    (board.directory / "no-frames").unlink()
    assert client.picture(1.5).kind == KEYFRAME
    assert board.log().count("no frames") == 1, board.log()


def unknown_state(board):
    """見ている間、チップの様子が8秒分からないままなら、電源を1度だけ入れ直す"""
    client = Client(board, H264)
    client.picture()
    mode, board.mode = board.mode, (0, 0, 0)
    board.show("unknown")
    client.watch(1)
    client.close()
    time.sleep(8)
    client = Client(board, H264)
    client.watch(7)
    assert board.restarts == 0
    client.watch(3)
    assert board.restarts == 1
    client.watch(10)
    assert board.restarts == 1
    board.switch(*mode)
    client.picture(1)


def low_power(board):
    """省電力では、誰も頼まなければ10秒で電源を切り、頼まれれば入れる"""
    (board.directory / "low-power").touch()
    time.sleep(9)
    assert board.read("power") == "on"
    within(3, lambda: board.read("power") == "off")
    # 自分が切ったことは、起動し直しても忘れない
    board.process.kill()
    within(2, lambda: board.starts == 2)
    display = Client(board)
    display.status()
    assert board.read("power") == "off"
    client = Client(board, JPEG)
    client.picture(3)
    assert board.read("power") == "on"
    assert not (board.directory / "asleep").exists()


def low_power_snapshot(board):
    """省電力で切れているときも、頼んだ1枚が撮れる。PCが映像を出していなければ、サーバーが諦める前に答える"""
    board.wake = 2.5
    (board.directory / "low-power").touch()
    within(13, lambda: board.read("power") == "off")
    header, _, seconds = snapshot(board)
    assert header["ok"] and 2.5 < seconds < 3.5, (header, seconds)
    board.mode = (0, 0, 0)
    within(13, lambda: board.read("power") == "off")
    header, _, seconds = snapshot(board)
    assert header["message"] == "no signal" and 4 < seconds < 4.9, (header, seconds)


def low_power_ends(board):
    """省電力をやめれば、頼まれなくても電源を入れる"""
    (board.directory / "low-power").touch()
    within(13, lambda: board.read("power") == "off")
    (board.directory / "low-power").unlink()
    within(2, lambda: board.read("power") == "on")


def capture_off(board):
    """使う人が切った取り込みは、省電力でも入れない"""
    (board.directory / "low-power").touch()
    client = Client(board, H264)
    client.picture()
    board.drive("power", "off")
    assert client.watch(1)[-1].kind == NO_SIGNAL
    time.sleep(12)
    board.process.kill()
    within(2, lambda: board.starts == 2)
    assert {answer.kind for answer in Client(board, H264).watch(1)} == {NO_SIGNAL}
    assert board.read("power") == "off" and board.restarts == 0


def jpeg_fails(board):
    """JPEGの回路が失敗しても、H.264は続く"""
    viewer, client = Client(board, H264), Client(board, JPEG)
    viewer.picture()
    client.picture()
    (board.directory / "jpeg-core").write_text("fail")
    watching = pool.submit(viewer.watch, 8)
    answer = client.next()
    while answer.kind == KEYFRAME:
        answer = client.next()
    assert (answer.kind, answer.data) == (FAILED, b"JPEG encoder: the core failed"), answer
    header, _, seconds = snapshot(board, timeout_ms=200)
    assert header["message"] == "JPEG encoder: the core failed" and seconds < 0.5, header
    (board.directory / "jpeg-core").unlink()
    client.picture(6)
    answers = watching.result()
    near(rate(answers), 60)
    assert longest_gap(answers) < 0.2, longest_gap(answers)
    assert board.starts == 1


def jpeg_hangs(board):
    """JPEGの回路が応答しなくても、H.264が止まるのは5秒ごとに1秒だけ"""
    viewer, client = Client(board, H264), Client(board, JPEG)
    viewer.picture()
    (board.directory / "jpeg-core").write_text("hang")
    watching = pool.submit(viewer.watch, 9)
    time.sleep(0.5)
    client.watch(8)
    answers = watching.result()
    times = [answer.time for answer in answers]
    gaps = [b - a for a, b in zip(times, times[1:]) if b - a > 0.3]
    assert len(gaps) == 2 and max(gaps) < 1.3, gaps
    assert board.starts == 1


def video_hangs(board):
    """H.264の回路が応答しなければ、プログラムが終わり、起動し直した後に映像が戻る"""
    client = Client(board, H264)
    client.picture()
    (board.directory / "video-core").write_text("hang")
    try:
        client.watch(3)
        raise AssertionError("still connected")
    except EOFError:
        pass
    (board.directory / "video-core").unlink()
    assert Client(board, H264).picture(2).kind == KEYFRAME
    assert board.starts == 2 and "回路が応答しない" in board.log(), board.log()


def video_fails(board):
    """H.264の回路が失敗したら、理由を答えて開き直す。JPEGは続く"""
    viewer, client = Client(board, H264), Client(board, JPEG)
    viewer.picture()
    client.picture()
    (board.directory / "video-core").write_text("fail")
    watching = pool.submit(client.watch, 2)
    answers = viewer.watch(2)
    assert answers[-1].kind == FAILED and answers[-1].data == b"video encoder: the core failed"
    near(rate(watching.result()), 60)
    assert longest_gap(watching.result()) < 0.2, longest_gap(watching.result())
    (board.directory / "video-core").unlink()
    assert viewer.picture(1).kind == KEYFRAME
    states = ["1920x1080 60Hz", "video encoder: the core failed", "1920x1080 60Hz"]
    within(1, lambda: re.findall(r"^\d.*Hz|^video encoder: .*", board.log(), re.M) == states)
    assert board.log().count("capture: open") == 1, board.log()


def watchdog(board):
    """動いていることを、暇でも忙しくても、systemdに1秒ごとに知らせる"""
    time.sleep(3)
    idle = board.alive
    Client(board, JPEG).watch(3)
    assert idle >= 2 and 2 <= board.alive - idle <= 5, (idle, board.alive)


CHECKS = [
    h264, both_cores, one_h264, status, nonsense, slow_reader, many_clients, snapshots, signals,
    frames_stop, unknown_state, low_power, low_power_snapshot, low_power_ends, capture_off, jpeg_fails,
    jpeg_hangs, video_hangs, video_fails, watchdog,
]
