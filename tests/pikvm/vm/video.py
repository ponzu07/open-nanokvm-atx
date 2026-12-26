#!/usr/bin/python3
"""映像プログラムの代わり。用意してある動画を、crates/common/src/video.rsの取り決めどおりに渡す。

/run/test-videoの中のファイルで、映すものを変える。受け取った設定は、そこのcommandsに1行ずつ書く。
"""

import contextlib
import json
import os
import socket
import struct
import threading
import time

CODEC, NEXT, KEY, BITRATE, QUALITY, FPS, GOP = range(7)
JPEG, H264 = range(2)
DELTA, KEYFRAME, NO_SIGNAL, FAILED = range(4)
RATE = 30
SETTINGS = '/run/test-video/'

encoder = threading.Lock()


def load(name):
    """動画1つ。大きさと、方式ごとの、1枚ずつのデータ。"""
    with open(f'/pikvm-test/{name}.json') as file:
        size = json.load(file)
    with open(f'/pikvm-test/{name}.mjpeg', 'rb') as file:
        pictures = [b'\xff\xd8\xff' + data for data in file.read().split(b'\xff\xd8\xff')[1:]]
    with open(f'/pikvm-test/{name}.h264', 'rb') as file:
        # 1枚ごとに付けてある、2バイトの区切り(AUD)で分ける
        frames = [data[1:] for data in file.read().split(b'\0\0\0\1\x09')[1:]]
    return size, {JPEG: pictures, H264: frames}


CLIPS = {name: load(name) for name in ('first', 'second')}


def setting(name):
    with contextlib.suppress(FileNotFoundError), open(SETTINGS + name) as file:
        return file.read().strip()
    return ''


def note(*words):
    with open(SETTINGS + 'commands', 'a') as file:
        print(*words, file=file)


def serve(client):
    """つないだ相手1つ。NEXT1回につき、1件だけ答える。"""
    codec, owned, clip, index = None, False, None, 0
    values = {BITRATE: 8000, QUALITY: 80, FPS: 0, GOP: 0}
    last = 0
    try:
        while len(data := client.recv(4, socket.MSG_WAITALL)) == 4:
            command, zero, value = struct.unpack('<BBH', data)
            if command == CODEC:
                codec = value
                note('codec', value)
            elif command == KEY:
                index = 0
                note('key')
            elif command in values:
                values[command] = value
                note({BITRATE: 'bitrate', QUALITY: 'quality', FPS: 'fps', GOP: 'gop'}[command], value)
            elif command == NEXT:
                failure = setting('failure')
                if codec == H264 and not owned and not (owned := encoder.acquire(blocking=False)):
                    failure = 'the video encoder is in use'
                if failure or setting('no-signal'):
                    time.sleep(0.1)
                    text = failure.encode()
                    client.sendall(struct.pack('<IIHH', len(text), FAILED if failure else NO_SIGNAL, 0, 0) + text)
                    continue
                last = max(last + 1 / min(RATE, values[FPS] or RATE), time.monotonic())
                time.sleep(max(0, last - time.monotonic()))
                name = setting('clip') or 'first'
                if name != clip:
                    clip, index = name, 0
                (width, height), frames = CLIPS[clip]
                frames = frames[codec]
                if index == len(frames) or codec == H264 and values[GOP] and index == values[GOP]:
                    index = 0
                frame = frames[index]
                kind = KEYFRAME if codec == JPEG or index == 0 else DELTA
                index += 1
                client.sendall(struct.pack('<IIHH', len(frame), kind, width, height) + frame)
            else:
                note('unknown', command, value)
    except OSError:
        pass
    finally:
        if owned:
            encoder.release()
        client.close()


with socket.socket(socket.AF_UNIX) as listener:
    with contextlib.suppress(FileNotFoundError):
        os.unlink('/run/kvm/video.sock')
    listener.bind('/run/kvm/video.sock')
    listener.listen()
    while True:
        threading.Thread(target=serve, args=(listener.accept()[0],), daemon=True).start()
