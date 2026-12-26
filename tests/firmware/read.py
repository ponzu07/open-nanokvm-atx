"""HDMI受信チップの読み出し手順を、実機を使わずに調べる。"""
import ctypes
from pathlib import Path
import runpy
import unittest
from unittest.mock import patch

reader = runpy.run_path(Path(__file__).resolve().parents[2] / 'firmware/read-lt6911uxc.py')


class Bridge:
    def __init__(self):
        self.bank = None
        self.gate = False
        self.pages = []
        self.chip = bytes.fromhex('17 04 83')
        self.fail = False
        self.offset = [None] * 3

    def transfer(self, bus, request, transfer):
        assert request == 0x0707
        msg = transfer.msgs[0]
        assert msg.addr == 0x2b and msg.flags == 0
        command = ctypes.string_at(msg.buffer, msg.length)
        if transfer.count == 1:
            reg, val = command
            if reg == 0xff:
                self.bank = val
                return 1
            assert self.bank == 0x80
            if reg == 0xee:
                self.gate = bool(val)
                return 1
            assert self.gate
            if 0x5b <= reg <= 0x5d:
                self.offset[reg - 0x5b] = val
            elif reg == 0x5a:
                # FIFOの初期化、読み出し、待機だけを許す
                assert val in (0x80, 0x84, 0xa0, 0x90)
            else:
                assert (reg, val) in ((0x58, 0x21), (0x5e, 0x5f))
            return 1

        reply = transfer.msgs[1]
        assert transfer.count == 2 and reply.flags == 1 and reply.addr == 0x2b
        assert self.gate
        if self.bank == 0x81:
            assert command == b'\x00' and reply.length == 3
            payload = self.chip
        else:
            assert self.bank == 0x80 and command == b'\x5f' and reply.length == 32
            if self.fail:
                return 1
            self.pages.append(int.from_bytes(self.offset, 'big'))
            payload = bytes(32) if len(self.pages) == 1 else bytes(range(32))
        ctypes.memmove(reply.buffer, payload, len(payload))
        return 2


class Read(unittest.TestCase):
    def setUp(self):
        self.bridge = Bridge()
        self.enterContext(patch('fcntl.ioctl', self.bridge.transfer))
        self.enterContext(patch('time.sleep'))

    def test_only_program(self):
        image = reader['read_image'](None)
        self.assertFalse(self.bridge.gate)
        self.assertEqual(self.bridge.pages, [0, *range(0, 0x6000, 32)])
        self.assertEqual(image, bytes(range(32)) * 768)

    def test_wrong_chip(self):
        self.bridge.chip = bytes(3)
        with self.assertRaises(RuntimeError):
            reader['read_image'](None)
        self.assertFalse(self.bridge.gate)
        self.assertFalse(self.bridge.pages)

    def test_short_transfer(self):
        self.bridge.fail = True
        with self.assertRaises(OSError):
            reader['read_image'](None)
        self.assertFalse(self.bridge.gate)


if __name__ == '__main__':
    unittest.main()
