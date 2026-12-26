"""起動の流れの試験。TF-Aとbootは、本体に書くイメージそのもの(target/stage/boot/tf-a.img)を動かす。"""
import glob, random, struct, sys
from chip import *

TF_A_IMAGE = open('target/stage/boot/tf-a.img', 'rb').read()
[BL31] = glob.glob('target/arm-trusted-firmware-*/build/ax630c/release/bl31.bin')
BL31 = open(BL31, 'rb').read()
DAILY, FIRST_TRIAL = [TF_A_IMAGE, None], [None, TF_A_IMAGE]
failed = False


def check(name, got, want):
    global failed
    failed |= got != want
    print(f'ok {name}' if got == want else f'NG {name}: {got} (正しくは{want})')


def record(number, version):
    body = struct.pack('<I64s', number, version.encode()).ljust(504, b'\0')
    mixed = 1
    for (word,) in struct.iter_unpack('<I', body):
        mixed = ((mixed << 1 | mixed >> 31) & 0xffffffff) ^ word
    return b'ONKA' + struct.pack('<I', mixed) + body


def unit(slots, *numbers, **options):
    """numbersは、2つの置き場所の、ログインのあった順の番号。Noneなら空。"""
    unit = Unit(BL31, slots, **options)
    for area, number in enumerate(numbers):
        if number is None:
            continue
        chance = random.Random(area)
        put(unit, area, 0, record(number, f'1.0.{area}'))
        for offset, to, packed, size in ((4, DTB, 11_000, 40_000), (512, KERNEL, 1_300_007, 3_000_000)):
            data = struct.pack('<4sIII', b'20\1\0', size, packed, 0) + chance.randbytes(packed - 16)
            unit.expanded[data] = f'release {area}', to, chance.randbytes(size)
            words = [0, 0x55543322, 0x2000, packed] + [0] * 252
            put(unit, area, offset, struct.pack('<256I', *words) + data)
    return unit


def put(unit, area, offset, data):
    """置き場所のoffset KiBに書く。"""
    start = AREAS[area] + offset * KIB
    unit.disk[start:start + len(data)] = data


def starts(name, unit, system, resets=0):
    check(name, unit.start(), (system, resets))


def crc32(data):
    """CRC-32/MPEG-2"""
    crc = 0xffffffff
    for byte in data:
        crc ^= byte << 24
        for _ in range(8):
            crc = crc << 1 ^ (crc >> 31) * 0x104c11db7
    return crc


# SPLの代わりに置くものは、イメージに入っているものと同じ
check('TF-Aのイメージの中身', TF_A_IMAGE[1052:1056], struct.pack('<I', crc32(BL31 + bytes(-len(BL31) % 8))))

# ふだんの起動と、落ちたとき
daily = unit(DAILY, 3, 4)
starts('電源を入れると、最後にログインのあったリリースが起動する', daily, 'release 1')
check('その目印', hex(daily.flags), hex(SLOT_A | STARTED))
check('ウォッチドッグの、電源を入れたときの様子がログに残る', daily.log(),
      'boot: FLAGS, USR, WDT0: 00000004 00000000 00000001 00002af9 00001234 00080000\n')
starts('落ちると、純正が起動する', daily, 'stock B')
starts('そのあとは、純正が起動し続ける', daily, 'stock B')
daily.flags = SLOT_A | A_OK | STARTED
starts('純正から戻れる', daily, 'release 1')
daily.flags |= A_OK
starts('15分使えたあとに落ちたら、一度だけ同じものが起動する', daily, 'release 1')
starts('続けて落ちると、純正が起動する', daily, 'stock B')
daily.power_on()
starts('電源を入れ直すと、いつものリリースに戻る', daily, 'release 1')

# 新しいリリースを試す
updated = unit(DAILY, 0, 4)
starts('まだログインのないリリースは、電源を入れても起動しない', updated, 'release 1')
updated.flags = SLOT_A | A_OK | TRIAL | STARTED
starts('試すように頼むと、一度だけ起動する', updated, 'release 0')
check('その目印', hex(updated.flags), hex(SLOT_A | A_OK | STARTED))
starts('落ちると、前のリリースに戻る', updated, 'release 1')
starts('それも落ちると、純正が起動する', updated, 'stock B')

# 初めて試す。A側は純正のまま
first = unit(FIRST_TRIAL, 0)
starts('試す前に電源を入れ直すと、純正が起動する', first, 'stock A')
first.flags = SLOT_B | B_OK | TRIAL
starts('B側から試す', first, 'release 0')
check('その目印', hex(first.flags), hex(SLOT_B | STARTED))
starts('落ちると、純正に戻る', first, 'stock A')

# USRボタン
held = unit(DAILY, 3, 4)
held.is_pressed = lambda milliseconds: milliseconds < 3000
starts('USRを押しながら電源を入れると、純正が起動する', held, 'stock B', 1)
check('離すまで、純正に渡さない', round(held.core.time / 1e9), 3)
held.power_on()
held.is_pressed = lambda milliseconds: True
starts('押し続けても、純正が起動する', held, 'stock B', 1)
check('10秒で、純正に渡す', round(held.core.time / 1e9), 10)
held.flags = SLOT_A | A_OK | STARTED
starts('押したままでも、純正から戻れる', held, 'release 1')
held.power_on()
held.is_pressed = lambda milliseconds: milliseconds < 45
starts('すぐに離せば、いつものリリースが起動する', held, 'release 1')
held = unit(FIRST_TRIAL, 0)
held.is_pressed = lambda milliseconds: True
held.flags = SLOT_B | B_OK | TRIAL
starts('試すときに押していると、純正に戻る', held, 'stock A', 1)
held = unit([TF_A_IMAGE, TF_A_IMAGE], 3, 4)
held.is_pressed = lambda milliseconds: True
starts('純正がどちらの側にもなくても、行き来を繰り返さない', held, 'release 1', 1)

# 壊れているとき
starts('リリースがなければ、純正が起動する', unit(DAILY), 'stock B', 1)
for name, data in (('壊れた', record(4, 'x')[:-1] + b'\1'), ('消した', b'\xff' * 512)):
    damaged = unit(DAILY, 3, 4)
    put(damaged, 1, 0, data)
    starts(f'{name}記録は使わない', damaged, 'release 0')
for name, offset, data in (('カーネルがない', 512, bytes(4096)), ('デバイスツリーがない', 4, bytes(4096)),
                           ('カーネルが長すぎる', 512, struct.pack('<4I', 0, 0x55543322, 0, 32 << 20)),
                           ('カーネルが1バイト違う', 900, b'?')):
    damaged = unit(DAILY, 3, 4)
    put(damaged, 1, offset, data)
    starts(f'{name}: 純正が起動する', damaged, 'stock B', 1)
for part, name in ('emmc', 'eMMCが返事をしない'), ('gzipd', '展開が終わらない'):
    starts(f'{name}: ウォッチドッグがリセットし、純正が起動する', unit(DAILY, 3, 4, broken=part), 'stock B', 1)
torn = TF_A_IMAGE[:8192] + bytes(len(TF_A_IMAGE) - 8192)
starts('書きかけのTF-Aでは、何も起動しない', unit([torn, None], 3, 4), 'nothing')

# ログの置き場所に、ほかの内容があるとき
crashed = unit(DAILY, 3, 4)
crashed.write(LOG, struct.pack('<III', 0x43474244, 9, 9) + b'Panic: x\n')
crashed.start()
check('カーネルのログに続けて書く', crashed.log().split('\n')[0], 'Panic: x')
size = 65536 - 12
crashed = unit(DAILY, 3, 4)
crashed.write(LOG, struct.pack('<III', 0x43474244, size - 4, size) + b'y' * size)
crashed.start()
check('いっぱいなら、古いものから上書きする', (len(crashed.log()), crashed.log()[:3], crashed.log()[-1]), (size, 'yyy', '\n'))
crashed.write(LOG, struct.pack('<III', 0x43474244, size, size))
crashed.flags = 0
crashed.start()
check('終わりの先を指すログは、作り直す', crashed.log()[:5], 'boot:')

# カーネルから呼ぶTF-A
running = unit(DAILY, 3, 4)
running.start()
core = running.core
CPU_ON, AFFINITY_INFO = 0xc4000003, 0xc4000004
check('PSCIの版は1.1', core.call(0x84000000), 0x10001)
check('2つ目のコアは止まっている', core.call(AFFINITY_INFO, 1, 0), 1)
check('2つ目のコアを動かす', core.call(CPU_ON, 1, KERNEL + 64, 0x1234), 0)
check('動き出すまでは、もう一度動かせない', core.call(CPU_ON, 1, KERNEL + 64, 0x1234), -5)
second = Core(running, core)
second.run(core.registers[SYSTEM + 0xdc] | core.registers[SYSTEM + 0xe0] << 32, KERNEL + 64)
check('カーネルの指した場所から、EL1で動き出す',
      (second.cpu.reg_read(X[0]), second.cpu.reg_read(UC_ARM64_REG_PSTATE) & 0x3df), (0x1234, EL1))
check('動いていることが分かる', core.call(AFFINITY_INFO, 1, 0), 0)
check('3つ目のコアはない', core.call(CPU_ON, 2, KERNEL, 0), -2)
check('再起動できる', core.call(0x84000009), 'reset')

sys.exit(failed)
