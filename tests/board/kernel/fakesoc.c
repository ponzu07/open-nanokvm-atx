// SPDX-License-Identifier: GPL-2.0
/*
 * 試験用の基板のSoC。qemuには、AX630Cの周辺回路がない。
 *
 * board.dtsは、周辺回路のレジスターを、カーネルが使わないRAMにずらす。ドライバーが
 * レジスターに書くたびにwritten()が呼ばれ、本物の回路がする返事をRAMに書き込む。
 * 時間がたつと変わるものと割り込みは、CPUを1つ使って見張る。
 *
 * ウォッチドッグとGPIOは本物と同じように働く。HDMIの変換チップには、2560x1440、60Hzの
 * 信号が来ていて、EDIDも書き換えられる。取り込んだ映像と、符号化した映像の中身は空。
 * 音声は届かない。
 */

#define __DISABLE_TRACE_MMIO__	/* ここでの読み書きでは、written()を呼ばない */
#include <linux/init.h>
#include <linux/io.h>
#include <linux/irq.h>
#include <linux/kthread.h>
#include <linux/mm.h>
#include <linux/of.h>
#include <linux/of_address.h>
#include <linux/of_irq.h>
#include <linux/reboot.h>
#include <linux/vmalloc.h>
#include <trace/events/rwmmio.h>
#include "../clk/axera/clk-ax630c.h"

#define SOC		0xa0000000UL	/* board.dtsのrangesと同じ */
#define SOC_SIZE	0x20000000UL
#define MS(n)		((u64)(n) * NSEC_PER_MSEC)
#define NONE		0xffffffffU

static DEFINE_RAW_SPINLOCK(lock);
static void __iomem *gicd;

static void __iomem *map(u32 address, u32 size)
{
	return ioremap(SOC + address, size);
}

static int irq_of(struct device_node *np)
{
	return irq_get_irq_data(of_irq_get(np, 0))->hwirq;
}

/* 割り込みは、GICに直接書いて起こす。カーネルの関数は、呼び出し元が持つロックを取る */
static void raise(int irq)
{
	writel(BIT(irq % 32), gicd + 0x200 + irq / 32 * 4);
}

static bool idle(int irq)
{
	u32 pending = readl(gicd + 0x200 + irq / 32 * 4);
	u32 active = readl(gicd + 0x300 + irq / 32 * 4);

	return !((pending | active) & BIT(irq % 32));
}

/* --- 値の番地のほかに、書いたビットを1にする番地と、0にする番地があるレジスター --- */

static struct { void __iomem *value, *set, *clear; } aliases[400];
static int num_aliases;

static void add_alias(void __iomem *base, u32 value, u32 set, u32 clear)
{
	int i;

	for (i = 0; i < num_aliases; i++)
		if (aliases[i].value == base + value)
			return;
	if (WARN_ON(num_aliases == ARRAY_SIZE(aliases)))
		return;
	aliases[num_aliases].value = base + value;
	aliases[num_aliases].set = base + set;
	aliases[num_aliases++].clear = base + clear;
}

static void add_clock_alias(void __iomem *base, const struct ax630c_clk_desc *desc, u32 value)
{
	int i;

	for (i = 0; i < desc->num_alias_map; i++)
		if (desc->alias_map[i].offset == value)
			add_alias(base, value, desc->alias_map[i].set, desc->alias_map[i].clr);
	if (!desc->num_alias_map && desc->alias.has_alias)
		add_alias(base, value, value + desc->alias.set_stride,
			  value + desc->alias.clr_stride);
}

static void add_clock_controller(u32 address, const struct ax630c_clk_desc *desc)
{
	void __iomem *base = map(address, 0x10000);
	int i;

	for (i = 0; i < desc->num_clks; i++) {
		const struct ax630c_clk *clk = &desc->clks[i];

		if (clk->type == AX630C_MUX)
			add_clock_alias(base, desc, clk->mux.offset);
		if (clk->type == AX630C_DIV)
			add_clock_alias(base, desc, clk->div.offset);
		if (clk->type == AX630C_GATE)
			add_clock_alias(base, desc, clk->gate.offset);
	}
	for (i = 0; desc->resets && i < desc->resets->num_lines; i++)
		add_clock_alias(base, desc, desc->resets->lines[i].reg);
}

static void alias_poll(void)
{
	int i;

	for (i = 0; i < num_aliases; i++) {
		u32 set = readl_relaxed(aliases[i].set);
		u32 clear = readl_relaxed(aliases[i].clear);

		if (!set && !clear)
			continue;
		writel_relaxed(0, aliases[i].set);
		writel_relaxed(0, aliases[i].clear);
		writel_relaxed((readl_relaxed(aliases[i].value) | set) & ~clear, aliases[i].value);
	}
}

/* --- ウォッチドッグ0。TF-Aが動かしてある。時間が2回切れると、SoCをリセットする --- */

static void __iomem *wdt;
static u64 kicked;

static void wdt_poll(u64 now)
{
	u64 stage = div_u64(((u64)readl(wdt + 0x0c) << 16) * NSEC_PER_MSEC, 24000);

	if (!(readl(wdt) & 1) || readl(wdt + 0x30) == 0x61696370) {
		kicked = now;
	} else if (now - kicked > 2 * stage) {
		pr_emerg("fakesoc: the watchdog resets the board\n");
		emergency_restart();
	}
}

/* --- GPIO。1本ごとの語のビット0が出力の値、1が出力の向き。0x8cで今の値を読む --- */

static void __iomem *gpio[4];
static int gpio_irq[4];
static u32 gpio_seen[4];
static u64 bridge_ready;

static void gpio_poll(u64 now)
{
	int chip, line;

	for (chip = 0; chip < 4; chip++) {
		u32 old = readl(gpio[chip] + 0x8c), level = old;
		u32 raised = readl(gpio[chip] + 0xa4), pending = raised;

		for (line = 0; line < 32; line++) {
			u32 word = readl(gpio[chip] + 4 * line + 4);

			if (word & BIT(1))
				level = word & BIT(0) ? level | BIT(line) : level & ~BIT(line);
			else if ((word & BIT(9)) && ((level ^ gpio_seen[chip]) & BIT(line)))
				pending |= BIT(line);	/* 両方の変わり目を待つ線を、外から変えられた */
			if (word & BIT(8))		/* 受け取った */
				pending &= ~BIT(line);
		}
		gpio_seen[chip] = level;
		if (pending != raised)
			writel(pending, gpio[chip] + 0xa4);
		if (pending & ~raised)
			raise(gpio_irq[chip]);
		if (level == old)
			continue;
		writel(level, gpio[chip] + 0x8c);
		if (chip == 0 && (level & ~old & BIT(5)))	/* 変換チップの電源 */
			bridge_ready = now + MS(300);
	}

	/* 変換チップは、使えるようになると、割り込みの線(GPIO1の28)を下げて知らせる */
	if (bridge_ready && now > bridge_ready) {
		bridge_ready = 0;
		writel(BIT(28), gpio[1] + 0xa4);
		raise(gpio_irq[1]);
	}
}

/* --- HDMIの変換チップ(LT6911UXC)。レジスターは、0xffで選ぶ256個のバンクに分かれる --- */

static u8 (*bridge)[256], bridge_bank, bridge_reg;

/*
 * EDIDと機種名の入ったフラッシュ。中身は、バンク0x80の0x59と0x5fから、32バイトのFIFOを通して
 * 読み書きする。命令は、0x5aのビットが0に戻るときに効く。
 */
#define FLASH		0x018000
#define FLASH_MODEL	256	/* EDIDの後ろ */
static u8 flash[4096], fifo[32];
static u32 fifo_at;
static bool flash_writable;

static void flash_init(void)
{
	/* 正しいのは、頭と検査の値だけ */
	static const u8 edid[FLASH_MODEL] = {
		0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, [127] = 0x06,
	};
	static const char model[] = "NanoKVM_Pro (ATX-X) TEST0000\n";

	memset(flash, 0xff, sizeof(flash));
	memcpy(flash, edid, sizeof(edid));
	memcpy(flash + FLASH_MODEL, model, sizeof(model));
}

static void flash_command(const u8 *regs, u8 value)
{
	u32 at = (regs[0x5b] << 16 | regs[0x5c] << 8 | regs[0x5d]) - FLASH;
	u8 done = regs[0x5a] & ~value;
	int i;

	if (done & BIT(5))
		fifo_at = 0;
	if (done & BIT(2))
		flash_writable = true;
	if (done & BIT(0) && flash_writable)
		memset(flash, 0xff, sizeof(flash));
	if (done & BIT(4) && at <= sizeof(flash) - sizeof(fifo)) {
		if (regs[0x5e] == 0x5f)
			memcpy(fifo, flash + at, sizeof(fifo));
		for (i = 0; regs[0x5e] == 0xc0 && flash_writable && i < sizeof(fifo); i++)
			flash[at + i] &= fifo[i];
		fifo_at = 0;
	}
	if (done & (BIT(0) | BIT(3) | BIT(4)))
		flash_writable = false;
}

static void bridge_init(void)
{
	static const struct { u8 bank, reg, value; } values[] = {
		{ 0x81, 0x00, 0x17 }, { 0x81, 0x01, 0x04 }, { 0x81, 0x02, 0x83 },	/* 型番 */
		{ 0x81, 0x08, 0xee },
		{ 0x86, 0xa3, 0x55 }, { 0x86, 0xa5, 0x88 },	/* 映像は来ていて、音声はない */
		{ 0x85, 0xea, 2560 >> 8 }, { 0x85, 0xeb, 2560 & 0xff },
		{ 0x85, 0xf0, 1440 >> 8 }, { 0x85, 0xf1, 1440 & 0xff },
		{ 0xd4, 0x26, 2720 >> 8 }, { 0xd4, 0x27, 2720 & 0xff },
		{ 0xd4, 0x32, 1481 >> 8 }, { 0xd4, 0x33, 1481 & 0xff },
		{ 0x85, 0x48, 0x01 }, { 0x85, 0x49, 0xd8 }, { 0x85, 0x4a, 0x08 },	/* 120840kHz、2画素ずつ */
	};
	int i;

	flash_init();
	bridge = vzalloc(256 * 256);
	for (i = 0; i < ARRAY_SIZE(values); i++)
		bridge[values[i].bank][values[i].reg] = values[i].value;
}

static u8 bridge_read(void)
{
	if (bridge_bank == 0x80 && bridge_reg == 0x5f)
		return fifo[fifo_at++ % sizeof(fifo)];
	return bridge_reg == 0xff ? bridge_bank : bridge[bridge_bank][bridge_reg++];
}

static void bridge_write(bool first, u8 data)
{
	if (first) {
		bridge_reg = data;
	} else if (bridge_reg == 0xff) {
		bridge_bank = data;
	} else if (bridge_bank == 0x80 && bridge_reg == 0x59) {
		fifo[fifo_at++ % sizeof(fifo)] = data;
	} else {
		if (bridge_bank == 0x80 && bridge_reg == 0x5a)
			flash_command(bridge[0x80], data);
		bridge[bridge_bank][bridge_reg++] = data;
	}
}

/* --- I2C。HDMIの変換チップ(0x2b)と、書くだけの表示器(0x3c)がいる --- */

static struct i2c {
	void __iomem *base;
	int irq;
	u32 seen, pending;
	bool started;
} i2cs[2];
static int num_i2cs;

static void i2c_poll(struct i2c *i2c)
{
	u32 target = readl(i2c->base + 0x04) & 0x3ff, command = readl(i2c->base + 0x10);
	u32 mask = readl(i2c->base + 0x30), left = BIT(31);
	bool read = command & BIT(8);

	/* 割り込みは、前のものが片付いてから起こす */
	if (i2c->pending && idle(i2c->irq)) {
		writel(i2c->pending, i2c->base + 0x2c);
		writel(i2c->pending, i2c->base + 0x34);
		i2c->pending = 0;
		raise(i2c->irq);
	} else if (!(readl(i2c->base + 0x6c) & 1)) {
		i2c->pending = 0;
		i2c->started = false;
		i2c->seen = NONE;
		writel(NONE, i2c->base + 0x10);
		writel(0, i2c->base + 0x78);
	} else if (command != i2c->seen) {
		if (target == 0x2b && read)
			left |= bridge_read();
		else if (target == 0x2b)
			bridge_write(!i2c->started, command);
		if (target == 0x2b || target == 0x3c)
			i2c->pending |= read ? BIT(2) : 0;	/* 受け取った */
		else
			i2c->pending |= BIT(6);			/* 相手がいない */
		writel(i2c->pending & BIT(6) ? 1 : 0, i2c->base + 0x80);
		i2c->started = !(command & BIT(9));
		if (command & BIT(9))
			i2c->pending |= BIT(9);			/* 終わった */
		i2c->pending |= mask & BIT(4);			/* 次を送れる */
		i2c->seen = left;
		writel(left, i2c->base + 0x10);
		writel(read, i2c->base + 0x78);
	} else if ((mask & BIT(4)) && !i2c->pending && idle(i2c->irq)) {
		i2c->pending = BIT(4);
	}
}

static void i2c_poll_all(void)
{
	int i;

	for (i = 0; i < num_i2cs; i++)
		i2c_poll(&i2cs[i]);
}

/* --- 映像の取り込み。バッファーがあれば、60Hzで1枚ずつ取り込んだことにする --- */

static void __iomem *vin;
static int vin_irq;
static u64 next_frame;
static bool armed;

static void vin_poll(u64 now)
{
	u32 clear = readl(vin + 0x54), trigger = readl(vin + 0x140cc);

	if (clear) {
		writel(0, vin + 0x54);
		writel(readl(vin + 0x5c) & ~clear, vin + 0x5c);
	}
	if ((trigger & 1) && !armed) {
		writel(trigger & ~1, vin + 0x140cc);
		armed = true;
		next_frame = max(next_frame, now);
	}
	if (armed && now >= next_frame && (readl(vin + 0x6404) & 1)) {
		armed = false;
		next_frame += NSEC_PER_SEC / 60;
		if (readl(vin + 0x50) & BIT(9)) {
			writel(BIT(9), vin + 0x5c);
			raise(vin_irq);
		}
	}
}

/* --- 符号化回路。メモリーに並んだ命令を順に実行し、符号化は一瞬で終わる --- */

#define COMMANDS	0x7f800000UL	/* デバイスツリーのvenc-cmdbuf */
#define COMMANDS_SIZE	0x800000UL

static void __iomem *venc, *commands;
static int venc_irq;
static bool venc_running, venc_waiting, venc_raised;
static u64 pc;
static u32 ready;

static u32 __iomem *command_at(u64 address)
{
	if (address < COMMANDS || address >= COMMANDS + COMMANDS_SIZE)
		return NULL;
	return commands + (address - COMMANDS);
}

static void venc_raise(u32 bits)
{
	writel(readl(venc + 0x44) | bits, venc + 0x44);
	venc_raised = true;
	raise(venc_irq);
}

static void venc_run(void)
{
	u32 __iomem *command, *status;
	int i;

	while ((command = command_at(pc))) {
		u32 word = readl(command), count = (word >> 16) & 0x3ff, reg = word & 0xffff;

		switch (word >> 27) {
		case 0x01:	/* レジスターに書く */
			for (i = 0; i < count; i++)
				writel(readl(command + 1 + i), venc + reg + 4 * i);
			if (reg == 0x1014 && (readl(command + 1) & 1)) {
				writel(0x805, venc + 0x1004);	/* 1枚できた */
				writel(1024, venc + 0x1024);	/* その大きさ */
			}
			pc += ALIGN(1 + count, 2) * 4;
			break;
		case 0x16:	/* レジスターを書き出す */
			status = command_at(readl(command + 1) | (u64)readl(command + 2) << 32);
			for (i = 0; status && i < count; i++)
				writel(readl(venc + reg + 4 * i), status + i);
			pc += 16;
			break;
		case 0x02:	/* 終わり */
			venc_running = false;
			writel(readl(venc + 0x40) & ~1, venc + 0x40);
			venc_raise(BIT(0));
			return;
		case 0x19:	/* 次の命令の並びへ。まだなければ待つ */
			if (!venc_waiting)
				writel(readl(venc + 0x0c) + 1, venc + 0x0c);
			if (!(word & BIT(26))) {
				if (!venc_waiting && (word & BIT(25)))
					venc_raise(BIT(7));
				venc_waiting = true;
				ready = readl(venc + 0x60);
				return;
			}
			if (!venc_waiting && (word & BIT(25)))
				venc_raise(BIT(6));
			venc_waiting = false;
			writel(readl(command + 3), venc + 0x68);
			pc = readl(command + 1) | (u64)readl(command + 2) << 32;
			break;
		default:	/* 符号化が終わるのを待つものなど */
			pc += 8;
		}
	}
	pr_err("fakesoc: the encoder ran out of its commands at %#llx\n", pc);
	venc_running = false;
	venc_raise(BIT(3));
}

static void venc_poll(void)
{
	if (venc_raised) {
		if (!idle(venc_irq))
			return;
		venc_raised = false;
		writel(0, venc + 0x44);
	}
	if (!(readl(venc + 0x40) & 1)) {
		if (venc_running)
			venc_raise(BIT(4));	/* 止められた */
		venc_running = venc_waiting = false;
	} else if (!venc_running) {
		venc_running = true;
		venc_waiting = false;
		pc = readl(venc + 0x50) | (u64)readl(venc + 0x54) << 32;
		venc_run();
	} else if (venc_waiting && readl(venc + 0x60) != ready) {
		venc_run();
	}
}

/* --- */

static void poll(void)
{
	u64 now = ktime_get_mono_fast_ns();

	wdt_poll(now);
	gpio_poll(now);
	i2c_poll_all();
	vin_poll(now);
	venc_poll();
}

/* ドライバーがレジスターに書いた直後、次に進む前に呼ばれる */
static void written(void *data, unsigned long caller, unsigned long caller0, u64 value, u8 width,
		    volatile void __iomem *address)
{
	unsigned long virt = (unsigned long)address, phys, flags;

	if (!is_vmalloc_addr((void *)virt))
		return;
	phys = page_to_phys(vmalloc_to_page((void *)virt));
	if (phys < SOC || phys >= SOC + SOC_SIZE)
		return;
	raw_spin_lock_irqsave(&lock, flags);
	switch (phys - SOC) {
	case 0x4840000:	/* ウォッチドッグ */
		wdt_poll(ktime_get_mono_fast_ns());
		break;
	case 0x4800000: case 0x4801000: case 0x6000000: case 0x6001000:
		gpio_poll(ktime_get_mono_fast_ns());
		break;
	case 0x4850000 ... 0x4857fff:
		i2c_poll_all();
		break;
	case 0x2400000 ... 0x24fffff:
		vin_poll(ktime_get_mono_fast_ns());
		break;
	case 0x4010000 ... 0x401ffff:	/* 命令の並びができてから動かす */
		break;
	default:
		alias_poll();
	}
	raw_spin_unlock_irqrestore(&lock, flags);
}

static int watch(void *unused)
{
	unsigned long flags;

	for (;;) {
		raw_spin_lock_irqsave(&lock, flags);
		poll();
		raw_spin_unlock_irqrestore(&lock, flags);
		usleep_range(20, 50);
	}
	return 0;
}

static int __init fakesoc_init(void)
{
	struct task_struct *task;
	struct device_node *np;
	void __iomem *base;
	int i;

	gicd = ioremap(0x08000000, 0x1000);

	add_clock_controller(0x2210000, &ax630c_pllc_desc);
	add_clock_controller(0x1900000, &ax630c_cpu_desc);
	add_clock_controller(0x2340000, &ax630c_common_desc);
	add_clock_controller(0x4600000, &ax630c_dispc_desc);
	add_clock_controller(0x10030000, &ax630c_flash_desc);
	add_clock_controller(0x4430000, &ax630c_mm_desc);
	add_clock_controller(0x4870000, &ax630c_periph_desc);
	add_clock_controller(0x4030000, &ax630c_vpu_desc);
	add_alias(map(0x2390000, 0x1000), 0x24, 0x28, 0x2c);	/* 次に起動する側 */

	/* 映像の入口の、クロックとリセット */
	base = map(0x2500000, 0x1000);
	for (i = 0; i < 5; i++)
		add_alias(base, 4 * i, 0xc8 + 8 * i, 0xcc + 8 * i);
	add_alias(base, 0x14, 0x218, 0x21c);
	writel(0x5af, base);
	writel(NONE, base + 0x0c);
	writel(0x7fffff, base + 0x10);

	for_each_compatible_node(np, NULL, "snps,dw-apb-uart") {
		base = of_iomap(np, 0);
		writel(0x60, base + 0x14);	/* 送る場所は、いつも空いている */
		writel(0x3430312a, base + 0xf8);
		writel(0x00043f32, base + 0xf4);
	}

	/* 温度計。45度 */
	base = map(0x2000000, 0x1000);
	writel(434, base + 0x78);
	writel(500, base + 0xb0);

	/* HDMIの音声。2チャンネルを受けるだけのもの */
	base = map(0x6051000, 0x1000);
	writel(BIT(6), base + 0x1f4);
	writel(4, base + 0x1f0);

	wdt = map(0x4840000, 0x1000);
	writel(10986, wdt + 0x0c);
	writel(1, wdt);
	kicked = ktime_get_mono_fast_ns();

	gpio[0] = map(0x4800000, 0x1000);
	gpio[1] = map(0x4801000, 0x1000);
	gpio[2] = map(0x6000000, 0x1000);
	gpio[3] = map(0x6001000, 0x1000);
	writel(BIT(28), gpio[1] + 0x8c);
	writel(BIT(2), gpio[3] + 0x8c);		/* USRボタンは、押されていない */
	gpio_irq[1] = irq_of(of_find_node_by_path("/soc/gpio@4801000"));
	gpio_irq[3] = irq_of(of_find_node_by_path("/soc/gpio@6001000"));

	bridge_init();
	for_each_compatible_node(np, NULL, "snps,designware-i2c") {
		base = of_iomap(np, 0);
		writel(0x44570140, base + 0xfc);
		writel(0x3230312a, base + 0xf8);
		writel(0x000f0f0e, base + 0xf4);
		writel(15, base + 0x74);
		writel(NONE, base + 0x10);
		i2cs[num_i2cs].base = base;
		i2cs[num_i2cs++].irq = irq_of(np);
	}

	vin = map(0x2400000, 0x100000);
	writel(0xffff7ff8, vin + 0x150);
	vin_irq = irq_of(of_find_node_by_path("/soc/video-capture@2400000"));

	venc = map(0x4010000, 0x10000);
	writel(0x43421500, venc);
	writel(0x90001000, venc + 0x1000);
	commands = ioremap_wc(COMMANDS, COMMANDS_SIZE);
	venc_irq = irq_of(of_find_node_by_path("/soc/video-encoder@4010000"));

	task = kthread_create(watch, NULL, "fakesoc");
	if (IS_ERR(task))
		return PTR_ERR(task);
	kthread_bind(task, 2);
	wake_up_process(task);
	return register_trace_rwmmio_post_write(written, NULL);
}
arch_initcall(fakesoc_init);
