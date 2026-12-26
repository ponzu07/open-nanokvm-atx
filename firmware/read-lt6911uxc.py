# 読み出し手順はOneKVMの実装を参考にした。著作権表示はLICENSE-MITを参照。
"""LT6911UXCのプログラム領域を2回読み、一致したときだけ標準出力に送る。"""
import ctypes as ct
import fcntl
from pathlib import Path
import signal
import sys
import time

CHIP = Path('/sys/bus/i2c/devices/0-002b/of_node/compatible')
INFO = Path('/proc/lt6911_info')
I2C_RDWR = 0x0707
PAGE = 32
SIZE = 0x6000


class Message(ct.Structure):
    _fields_ = [('addr', ct.c_uint16), ('flags', ct.c_uint16), ('length', ct.c_uint16),
                ('buffer', ct.c_void_p)]


class Transfer(ct.Structure):
    _fields_ = [('msgs', ct.POINTER(Message)), ('count', ct.c_uint32)]


def transfer(bus, command, read=0):
    data = ct.create_string_buffer(command)
    result = ct.create_string_buffer(read)
    messages = (Message * 2)(
        Message(0x2b, 0, len(command), ct.addressof(data)),
        Message(0x2b, 1, read, ct.addressof(result)),
    )
    count = 2 if read else 1
    if fcntl.ioctl(bus, I2C_RDWR, Transfer(messages, count)) != count:
        raise OSError('I2Cの転送が途中で止まった')
    return result.raw


def registers(bus, *commands):
    # 各レジスターはSTOPを送って確定する。一括転送するとチップIDも読めない。
    for command in commands:
        transfer(bus, bytes(command))


def read_page(bus, offset):
    registers(bus, (0xff, 0x80), (0x5e, 0x5f), (0x5a, 0xa0), (0x5a, 0x80),
              (0x5b, 0), (0x5c, offset >> 8), (0x5d, offset & 255), (0x5a, 0x90))
    time.sleep(0.005)
    registers(bus, (0xff, 0x80), (0x5a, 0x80), (0x58, 0x21))
    return transfer(bus, b'\x5f', PAGE)


def read_image(bus):
    try:
        registers(bus, (0xff, 0x80), (0xee, 1), (0xff, 0x81))
        if transfer(bus, b'\x00', 3) != bytes.fromhex('17 04 83'):
            raise RuntimeError('LT6911UXCを確認できない')
        registers(bus, (0xff, 0x80), (0x5a, 0x84))
        time.sleep(0.001)
        registers(bus, (0x5a, 0x80))
        read_page(bus, 0)  # 最初は前の内容が返ることがある
        return b''.join(read_page(bus, offset) for offset in range(0, SIZE, PAGE))
    finally:
        registers(bus, (0xff, 0x80), (0xee, 0))


def interrupted(*_):
    raise InterruptedError('読み出しの中断')


def main():
    if sys.stdout.isatty():
        sys.exit('出力先にファイルを指定する')
    if CHIP.read_bytes().split(b'\x00')[0] != b'lontium,lt6911uxc':
        sys.exit('対象の基板ではない')
    if (INFO / 'power').read_text().strip() != 'on':
        sys.exit('HDMI受信チップの電源が切れている')
    for sig in signal.SIGTERM, signal.SIGHUP:
        signal.signal(sig, interrupted)
    with open('/dev/i2c-0', 'rb+', buffering=0) as bus:
        first = read_image(bus)
        if first != read_image(bus) or len(set(first)) < 8:
            sys.exit('読み出し結果が一致しないか、データが空')
    sys.stdout.buffer.write(first)


if __name__ == '__main__':
    main()
