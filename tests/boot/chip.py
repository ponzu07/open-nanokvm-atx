"""AX630Cと純正のSPLの模型。CPUはUnicorn(QEMUのCPUの部分)で、まわりの回路はここで作る。

想定していないレジスターに触ると、試験は失敗する。
"""
import ctypes, mmap, struct
from unicorn import *
from unicorn.arm64_const import *
from spl import *

RAM, RAM_SIZE = 0x40000000, 0x40000000
TF_A, LOADER, DTB, KERNEL, LOG = 0x40040000, 0x5c000400, 0x40001000, 0x40200000, 0x480d8000
KIB = 1024
# 区画の、eMMCの先頭からの位置。リリースは、カーネルの2つの区画の後ろ半分にある
TF_A_PARTITIONS = 1280 * KIB, 1536 * KIB
AREAS = (22272 + 32768) * KIB, (87808 + 32768) * KIB

GIC, SYSTEM, WDT, CLOCK, UART = 0x01850000, 0x02340000, 0x04840000, 0x04870000, 0x04880000
EMMC, PADS, FLAGS, GPIO3 = 0x01b40200, 0x02300000, 0x02390024, 0x06001000
GZIPD, RESET_SET, RESET_CLEAR = 0x10410000, 0x10034014, 0x10038014
READABLE = {SYSTEM + 0xa8, WDT, WDT + 0x0c, WDT + 0x24, CLOCK, EMMC + 0x30, GPIO3 + 0x0c, GZIPD + 0x24}
WRITABLE = {SYSTEM + 0xdc, SYSTEM + 0xe0, WDT, WDT + 0x0c, WDT + 0x18, WDT + 0x30, CLOCK + 0xa8, CLOCK + 0xb0,
            CLOCK + 0xb8, CLOCK + 0xc0, CLOCK + 0xdc, EMMC, EMMC + 4, EMMC + 8, EMMC + 0x0c, PADS + 0x60,
            PADS + 0x4090, PADS + 0x2024, GPIO3 + 0x0c, RESET_SET, RESET_CLEAR,
            *range(GZIPD + 4, GZIPD + 0x1c, 4)}

EL1, EL3 = 0x3c5, 0x3cd  # 割り込みを止めた、EL1とEL3のPSTATE
# レジスターの番号。CRn、CRm、op0、op1、op2
SCR_EL3, SPSR_EL3 = (1, 1, 3, 6, 0), (4, 0, 3, 6, 0)
ESR_EL3, VBAR_EL3 = (5, 2, 3, 6, 0), (12, 0, 3, 6, 0)
SCTLR_EL1 = (1, 0, 3, 0, 0)
ERET, SMC = struct.pack('<I', 0xd69f03e0), struct.pack('<I', 0xd4000003)
CALLER = 0x03000000  # 模型だけにあるメモリー。ここからPSCIを呼ぶ
X = [globals()[f'UC_ARM64_REG_X{number}'] for number in range(8)]


class Unit:
    """本体。落ちてもレジスターのflagsとメモリーは残り、電源を切るとeMMCだけが残る。"""

    def __init__(self, bl31, slots, broken=None):
        """slotsは、A側とB側のTF-Aのイメージ。純正ならNone。"""
        self.bl31, self.slots, self.broken = bl31, slots, broken
        self.disk = mmap.mmap(-1, 160 << 20)
        self.expanded = {}  # 圧縮したデータと、展開した結果
        self.is_pressed = lambda milliseconds: False
        self.power_on()

    def power_on(self):
        self.flags = 0
        self.ram = mmap.mmap(-1, RAM_SIZE)
        self.write(LOG, bytes(range(256)) * 256)  # 電源を入れた直後のメモリーには、でたらめな値がある

    def read(self, address, size):
        return self.ram[address - RAM:address - RAM + size]

    def write(self, address, data):
        self.ram[address - RAM:address - RAM + len(data)] = data

    def start(self):
        """システムが動き出すまで動かす。動いたものと、そこまでのリセットの回数を返す。"""
        for resets in range(6):
            slot, self.flags = select(self.flags)
            image = self.slots[slot]
            if image is None:
                self.flags |= (A_OK, B_OK)[slot]  # 純正は、起動し終えると印を付ける
                return 'stock ' + 'AB'[slot], resets
            if not accepts(image):
                return 'nothing', resets
            self.write(TF_A, self.bl31)
            self.write(LOADER, b'\xff' * 4096)  # 純正のU-Boot。動いてはならない
            self.core = Core(self)
            end = self.core.run(TF_A, KERNEL)
            if end != 'reset':
                return end or self.core.release(), resets
        return 'loop', resets

    def log(self):
        """Linuxのpersistent_ramの形のログを、古い順に読む。"""
        magic, end, size = struct.unpack('<III', self.read(LOG, 12))
        assert magic == 0x43474244
        data = self.read(LOG + 12, size)
        return (data[end:] + data[:end]).decode()


class Core:
    """1つのコアと、そこから触る回路。リセットのたびに作り直す。"""

    def __init__(self, unit, first=None):
        self.unit, self.number = unit, 0 if first is None else 1
        # ウォッチドッグの値は、TF-Aが動かし直す前のもの
        self.registers = {WDT: 1, WDT + 0x0c: 0x2af9, WDT + 0x24: 0x1234, CLOCK: 1 << 19} if first is None else first.registers
        self.time = 0  # ナノ秒
        self.own = {}  # Unicornの知らない、Cortex-A53だけのレジスター
        self.end = self.transfer = self.watched = None
        self.areas = []
        cpu = self.cpu = Uc(UC_ARCH_ARM64, UC_MODE_ARM)
        cpu.ctl_set_cpu_model(UC_CPU_ARM64_A53)
        cpu.mem_map_ptr(RAM, RAM_SIZE, UC_PROT_ALL, ctypes.addressof(ctypes.c_char.from_buffer(unit.ram)))
        cpu.mem_map(CALLER, 4096)
        cpu.mem_write(CALLER, SMC)
        cpu.reg_write(UC_ARM64_REG_CP_REG, (*SCR_EL3, 0x430))  # EL1も64bit
        for register in READABLE | WRITABLE | {GIC, GIC + 0x1000, GIC + 0x2000, UART, FLAGS}:
            page = register & ~0xfff
            try:
                cpu.mmio_map(page, 4096, self.load, page, self.store, page)
            except UcError:
                pass  # もう割り当てたページ
        cpu.hook_add(UC_HOOK_INTR, self.trap)
        cpu.hook_add(UC_HOOK_INSN, self.read_system, None, 1, 0, UC_ARM64_INS_MRS)
        cpu.hook_add(UC_HOOK_INSN, self.write_system, None, 1, 0, UC_ARM64_INS_MSR)

    def system(self, register, value=None):
        if value is None:
            return self.cpu.reg_read(UC_ARM64_REG_CP_REG, register)
        self.cpu.reg_write(UC_ARM64_REG_CP_REG, (*register, value))

    def enter(self, address, state):
        """EL1から、TF-Aの中にあるeretを使って移る。Unicornでは、ほかにEL3に入る方法がない。"""
        cpu, code = self.cpu, self.unit.bl31
        cpu.reg_write(UC_ARM64_REG_SP_EL1, cpu.reg_read(UC_ARM64_REG_SP))
        cpu.reg_write(UC_ARM64_REG_PSTATE, EL3)
        cpu.reg_write(UC_ARM64_REG_SP, cpu.reg_read(UC_ARM64_REG_SP_EL3))
        self.system(SPSR_EL3, state)
        cpu.reg_write(UC_ARM64_REG_ELR_EL3, address)
        cpu.emu_start(TF_A + next(at for at in range(0, len(code), 4) if code[at:at + 4] == ERET), address)
        cpu.ctl_remove_cache(address, address + 4)  # ここで止まる、という変換の結果を捨てる

    def run(self, start, stop, state=EL3):
        """stopに来たらNone、リセットしたら'reset'を返す。固まったら、ウォッチドッグがリセットする。"""
        cpu = self.cpu
        self.enter(start, state)
        while True:
            self.end = None
            cpu.emu_start(cpu.reg_read(UC_ARM64_REG_PC), stop, count=4_000_000)
            if self.end == 'smc':
                back, state = cpu.reg_read(UC_ARM64_REG_PC), cpu.reg_read(UC_ARM64_REG_PSTATE)
                self.enter(self.system(VBAR_EL3) + 0x400, EL3)
                cpu.reg_write(UC_ARM64_REG_ELR_EL3, back)
                self.system(SPSR_EL3, state)
                self.system(ESR_EL3, 0x17 << 26 | 1 << 25)
                continue
            if self.end or cpu.reg_read(UC_ARM64_REG_PC) == stop:
                return self.end
            # 期限は、2^16回を1つと数えて、30秒
            return 'reset' if self.watched == 30 * 24_000_000 >> 16 else 'hang'

    def release(self):
        """arm64のカーネルを起動する決まりを確かめ、どちらの置き場所のリリースかを返す。"""
        assert [self.cpu.reg_read(x) for x in X[:4]] == [DTB, 0, 0, 0]
        assert self.cpu.reg_read(UC_ARM64_REG_PSTATE) & 0x3df == EL1
        assert self.system(SCTLR_EL1) & 0x1005 == 0, 'MMUかキャッシュが入っている'
        assert self.watched and self.time < 1e9
        assert len(self.areas) == 2 and len(set(self.areas)) == 1
        return self.areas[0]

    def call(self, function, *arguments):
        """EL1から、PSCIを呼ぶ。"""
        for register, value in zip(X, (function, *arguments, 0, 0, 0)):
            self.cpu.reg_write(register, value)
        end = self.run(CALLER, CALLER + 4, EL1)
        return end or ctypes.c_int32(self.cpu.reg_read(X[0]) & 0xffffffff).value

    def trap(self, cpu, number, _):
        assert number == 13, f'例外{number}: {cpu.reg_read(UC_ARM64_REG_PC):#x}'
        self.end = 'smc'
        cpu.emu_stop()

    def read_system(self, cpu, register, key, _):
        key = key.op0, key.op1, key.crn, key.crm, key.op2
        if key in ((3, 3, 14, 0, 1), (3, 3, 14, 0, 2)):  # 24MHzのカウンター。読むたびに20マイクロ秒進める
            self.time += 20_000
            cpu.reg_write(register, self.time * 24 // 1000)
        elif key == (3, 0, 0, 0, 5):  # コアの番号
            cpu.reg_write(register, 1 << 31 | self.number)
        elif key[2] in (11, 15):
            cpu.reg_write(register, self.own.get(key, 0))
            cpu.reg_write(UC_ARM64_REG_PC, cpu.reg_read(UC_ARM64_REG_PC) + 4)
        else:
            return False
        return True

    def write_system(self, cpu, register, key, _):
        key = key.op0, key.op1, key.crn, key.crm, key.op2
        if key[2] not in (11, 15):
            return False
        self.own[key] = cpu.reg_read(register)
        cpu.reg_write(UC_ARM64_REG_PC, cpu.reg_read(UC_ARM64_REG_PC) + 4)
        return True

    def load(self, cpu, offset, size, page):
        address = page + offset
        assert size == 4 and offset % 4 == 0, hex(address)
        if address == UART + 0x14:
            return 0x60  # 送り終えている
        if address == FLAGS:
            return self.unit.flags
        if address == EMMC + 0x24:
            return 0  # コマンドを受け付けられる
        if address == GPIO3 + 0x8c:
            is_ready = self.registers[PADS + 0x2024] == 0xc3 and not self.registers[GPIO3 + 0x0c] & 2
            assert is_ready, 'USRボタンの端子が、入力になっていない'
            return 0 if self.unit.is_pressed(self.time / 1e6) else 4
        assert address in READABLE or page in (GIC, GIC + 0x1000, GIC + 0x2000, UART), f'読めない{address:#x}'
        return self.registers.get(address, 0)

    def store(self, cpu, offset, size, value, page):
        address = page + offset
        assert size == 4 and offset % 4 == 0, hex(address)
        registers = self.registers
        if address == FLAGS + 4:
            self.unit.flags |= value
        elif address == FLAGS + 8:
            self.unit.flags &= ~value
        elif address == EMMC + 0x30:  # 1を書いたビットが落ちる
            registers[address] = registers.get(address, 0) & ~value
        elif address == SYSTEM + 0xa8:
            assert value & 1
            self.end = 'reset'
            cpu.emu_stop()
        else:
            assert address in WRITABLE or page in (GIC + 0x1000, GIC + 0x2000, UART), f'書けない{address:#x}'
            registers[address] = value
            if address == WDT + 0x30 and value == 0x61696370 and registers[WDT + 0x18] == 0:
                assert registers[CLOCK + 0xa8] == 1 << 19, 'ウォッチドッグのクロックが24MHzではない'
                self.watched = registers[WDT + 0x0c]
            elif address == EMMC and self.transfer:
                self.read_blocks()
            elif address == EMMC + 0x0c:
                self.command(value)
            elif address == GZIPD + 4:
                self.expand()

    def command(self, command):
        if self.unit.broken == 'emmc':
            return
        registers = self.registers
        assert registers.get(EMMC + 0x30, 0) == 0
        registers[EMMC + 0x30] = 1  # コマンドが終わった
        if command == 0x0c1b0000:
            assert not self.transfer
            return
        size = registers[EMMC + 4]
        assert command == 0x123a0033 and size & 0xffff == 7 << 12 | 512 and size >> 16
        self.transfer = [registers[EMMC + 8] * 512, (size >> 16) * 512]
        self.read_blocks()

    def read_blocks(self):
        """DMA。アドレスが512KiBの倍数に来ると、続きのアドレスを待つ。"""
        to = self.registers[EMMC]
        start, left = self.transfer
        size = min(left, 512 * KIB - to % (512 * KIB))
        assert 0x50000000 <= to and to + size <= 0x5bff0000
        self.unit.write(to, self.unit.disk[start:start + size])
        self.transfer = [start + size, left - size] if left > size else None
        self.registers[EMMC + 0x30] |= 1 << 3 if self.transfer else 1 << 1
        self.source = start

    def expand(self):
        """イメージの展開。読み込みが1バイトでも違えば、失敗する。"""
        registers = self.registers
        assert registers[GZIPD + 4] == 0x1f01 and registers[RESET_SET] == registers[RESET_CLEAR] == 3 << 10
        start = registers[GZIPD + 0x14] * 8 - 16
        kind, output, size = struct.unpack('<III', self.unit.read(start, 12))
        assert registers[GZIPD + 0x10] == kind & 0xffff0000 | 16 << 11
        assert registers[GZIPD + 0x18] == size - 17 and registers[GZIPD + 0x0c] == output - 1
        area, to, raw = self.unit.expanded.get(self.unit.read(start, size), (None, None, b''))
        if self.unit.broken != 'gzipd':
            registers[GZIPD + 0x24] = 1 if raw else 2
        if raw:
            assert registers[GZIPD + 8] * 8 == to and len(raw) == output
            self.unit.write(to, raw)
            self.areas.append(area)
