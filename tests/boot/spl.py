"""純正のSPLの決まり。どちらの側を起動し、どのイメージを受け入れるか。"""
import struct

SLOT_A, SLOT_B, A_OK, B_OK, TRIAL, STARTED = 4, 8, 16, 32, 1 << 28, 1 << 29


def select(flags):
    """起動する側(A側なら0)と、そのあとのレジスター。「起動してよい」の印がなければ、前に起動し終えていないので、
    もう一方にする。"""
    for slot, ok in (SLOT_A, A_OK), (SLOT_B, B_OK):
        if flags & slot:
            flags ^= ok if flags & ok else SLOT_A | SLOT_B
            break
    else:
        flags |= SLOT_A
    return 0 if flags & SLOT_A else 1, flags


def total(data):
    return sum(struct.unpack(f'<{len(data) // 4}I', data)) & 0xffffffff


def accepts(image):
    words = struct.unpack('<256I', image[:1024])
    is_known = words[1] == 0x55543322 and words[0] == total(image[8:1024])
    return is_known and words[5] == total(image[1024:1024 + words[3]])
