#!/usr/bin/env python3
"""画面で選べる5つのEDIDを作る。EDIDは、受信側が何を映せるかをPCに伝える256バイトの表。

使い方: presets.py 出力先

E-EDID 1.3とCTA-861の書式から組み立てる。書式の部分は、open-nanokvm-proのpkgs/edid/mkedid.py
(https://github.com/GoogleBot42/open-nanokvm-pro, GPL-3.0)を元にした。
"""
import struct
import sys


def checksum(block):
    return -sum(block) & 0xff


def timing(clock, width, hblank, hfront, hsync, height, vblank, vfront, vsync, size, vpositive=False):
    """映像の形を1つ、詳しく書いたもの(18バイト)。clockはkHz、sizeは画面の幅と高さ(mm)。"""
    return struct.pack('<H15BB', clock // 10,
                       width & 0xff, hblank & 0xff, width >> 8 << 4 | hblank >> 8,
                       height & 0xff, vblank & 0xff, height >> 8 << 4 | vblank >> 8,
                       hfront & 0xff, hsync & 0xff, (vfront & 15) << 4 | vsync & 15,
                       hfront >> 8 << 6 | hsync >> 8 << 4 | vfront >> 4 << 2 | vsync >> 4,
                       size[0] & 0xff, size[1] & 0xff, size[0] >> 8 << 4 | size[1] >> 8,
                       0, 0, 0x1a | vpositive << 2)


def text(tag, value):
    return bytes([0, 0, 0, tag, 0]) + (value + b'\n').ljust(13)


def base_block(product, mark, size, timings, limits, standard):
    maker = 0
    for letter in 'NKV':
        maker = maker << 5 | ord(letter) - 64
    ratios = {(16, 10): 0, (4, 3): 1, (5, 4): 2, (16, 9): 3}
    block = bytes([0, 255, 255, 255, 255, 255, 255, 0])
    # 製品の番号を分けるのは、PCが前に選んでいたEDIDの設定を引き継がないようにするため。
    block += struct.pack('>H', maker) + struct.pack('<HHH', product, mark, product)
    block += bytes([40, 2026 - 1990, 1, 3])
    # デジタル、ガンマ2.2、RGB、標準の色はsRGB、最初の形がいちばん合う
    block += bytes([0x80, size[0] // 10, size[1] // 10, 0x78, 0x0e])
    block += bytes([0xee, 0x91, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54])
    # 640x480、800x600、1024x768の60Hz。BIOSが使う
    block += bytes([0x21, 0x08, 0x00])
    for width, ratio in standard:
        block += bytes([width // 8 - 31, ratios[ratio] << 6])
    block = block.ljust(54, b'\x01')
    vmin, vmax, hmin, hmax, clock = limits
    for part in (*timings, text(0xfc, b'open-nanokvm'),
                 text(0xfd, bytes([vmin, vmax, hmin, hmax, clock // 10, 0]))):
        block += part
    block += bytes([1])
    return block + bytes([checksum(block)])


def extension(timings, modes, tmds, forum):
    blocks = [(2, bytes(modes)),
              # 音は48kHzのステレオだけ。取り込みがほかの速さを知らないので、PCに直してもらう
              (1, bytes([0x09, 0x04, 0x07])),
              (4, bytes([1, 0, 0]))]
    hdmi = bytes([0x03, 0x0c, 0x00, 0x10, 0x00, 0, tmds // 5])
    if 95 in modes:
        hdmi += bytes([0x20, 0, 0x20, 1])       # 古いPCは、4K30をこちらで探す
    blocks.append((3, hdmi))
    if forum:
        blocks.append((3, bytes([0xd8, 0x5d, 0xc4, 1, forum // 5, 0x80, 0])))
    blocks.append((7, bytes([0, 0x4a])))        # RGBの範囲を選べる。画面の端は切らない
    data = b''.join(bytes([tag << 5 | len(body)]) + body for tag, body in blocks)
    block = bytes([2, 3, 4 + len(data), 0xf1]) + data + b''.join(timings)
    block = block.ljust(127, b'\0')
    return block + bytes([checksum(block)])


WIDE = (600, 340)
ULTRAWIDE = (800, 335)
HD60 = timing(148500, 1920, 280, 88, 44, 1080, 45, 4, 5, WIDE, True)
HD30 = timing(74250, 1920, 280, 88, 44, 1080, 45, 4, 5, WIDE, True)
HD125 = timing(286500, 1920, 80, 8, 32, 1080, 66, 52, 8, WIDE)
WQHD30 = timing(119000, 2560, 160, 48, 32, 1440, 21, 3, 5, WIDE)
WQHD60 = timing(241500, 2560, 160, 48, 32, 1440, 41, 3, 5, WIDE)
WQHD83 = timing(328250, 2560, 80, 8, 32, 1440, 58, 44, 8, WIDE)
WQHD90 = timing(351890, 2560, 80, 8, 32, 1440, 41, 27, 8, WIDE)
UW30 = timing(159870, 3440, 160, 48, 32, 1440, 41, 3, 10, ULTRAWIDE)
UW60 = timing(319750, 3440, 160, 48, 32, 1440, 41, 3, 10, ULTRAWIDE)
UHD30 = timing(297000, 3840, 560, 176, 88, 2160, 90, 8, 10, WIDE, True)
UHD39 = timing(336340, 3840, 80, 8, 32, 2160, 40, 26, 8, WIDE)

STANDARD = [(1600, (16, 9)), (1680, (16, 10)), (1440, (16, 10)), (1280, (5, 4)),
            (1280, (4, 3)), (1280, (16, 10)), (1152, (4, 3))]
WUXGA = (1920, (16, 10))
# CTA-861の番号。1080p60、720p60、1080p50、720p50、1080p30、1080p25、1080p24、720p30、576p、480p
MODES = [16, 4, 31, 19, 34, 33, 32, 62, 18, 17, 3, 2, 1]
HD120 = [63, 64]
UHD = [95, 94, 93]

# 名前とmarkは公式と同じ。サーバーは、本体に入っているEDIDの名前をmarkで見分ける
# (server/service/vm/edid.go)。
#
# 分配チップは、モニターのEDIDをこれで狭めたものをPCに見せる。拡張側に形を1つも書かなければ
# モニターの拡張側の形も消え、limitsとtmdsを超えるものが残らない。300MHzを超える形には
# forumも要る。モニターの側は、2つの上限を分けて書いているため。
#
# name: product, mark, size, 基本の形2つ, limits(垂直Hz、水平kHz、MHz), 標準の形,
#       拡張側の形, 番号, tmds, forum
PRESETS = {
    'nanokvm-pro-1920x1080-60': (
        0x1080, 0x36, WIDE, (HD60, HD30), (23, 120, 15, 136, 300), STANDARD,
        (), MODES + HD120, 300, 0),
    # 初期化したときのEDID
    'nanokvm-pro-2560x1440-60': (
        0x1440, 0x39, WIDE, (WQHD60, WQHD30), (23, 75, 15, 100, 250), [WUXGA] + STANDARD,
        (), MODES, 250, 0),
    'nanokvm-pro-3440x1440-60': (
        0x3440, 0x3f, ULTRAWIDE, (UW60, UW30), (23, 75, 15, 100, 320), [WUXGA] + STANDARD,
        (), MODES, 340, 360),
    'nanokvm-pro-3840x2160-30': (
        0x2130, 0x12, WIDE, (UHD30, WQHD60), (23, 120, 15, 136, 360), [WUXGA] + STANDARD,
        (WQHD90, WQHD30), UHD + MODES + HD120, 340, 360),
    # 39Hzを映せるモニターは少ないので、まず30Hzを勧める
    'nanokvm-pro-3840x2160-39': (
        0x2139, 0x30, WIDE, (UHD30, UHD39), (23, 125, 15, 145, 340), [WUXGA] + STANDARD,
        (WQHD83, HD125, WQHD60), UHD + MODES + HD120, 340, 360),
}

for name, (product, mark, size, timings, limits, standard, *rest) in PRESETS.items():
    edid = base_block(product, mark, size, timings, limits, standard) + extension(*rest)
    assert len(edid) == 256, name
    with open(f'{sys.argv[1]}/{name}.bin', 'wb') as file:
        file.write(edid)
