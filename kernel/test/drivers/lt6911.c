// SPDX-License-Identifier: GPL-2.0
/*
 * lt6911-manage.cを丸ごと取り込み、LT6911UXCの模型を相手に、カーネルも実機も使わずに試す。
 *
 * 模型のフラッシュの窓は、姉妹品のドライバー(drivers/gpu/drm/bridge/lontium-lt9611uxc.c)が
 * 説明するとおりに動く。0x5aのビット2が書き込み許可、0が消去、4が転送、5がFIFOの初期化、
 * 3が書き込み禁止。命令は、ビットが0に戻るときに効く。
 */
#include <errno.h>
#include <setjmp.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>

/* --- カーネルの代わり ------------------------------------------------------ */

typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;
typedef unsigned short umode_t;
typedef int irqreturn_t;

#define __user
#define HZ			1000
#define GFP_KERNEL		0
#define IRQF_TRIGGER_FALLING	2
#define IRQ_HANDLED		1
#define IRQ_WAKE_THREAD		2
#define PROBE_PREFER_ASYNCHRONOUS	1
#define ARRAY_SIZE(a)		(sizeof(a) / sizeof((a)[0]))
#define DIV_ROUND_CLOSEST(x, d)	(((x) + (d) / 2) / (d))
#define READ_ONCE(x)		(x)
#define IS_ERR(p)		((unsigned long)(p) >= (unsigned long)-4095)
#define PTR_ERR(p)		((long)(p))
#define module_param(name, type, mode)
#define str_on_off(on)		((on) ? "on" : "off")
#define strscpy(to, from)	snprintf(to, sizeof(to), "%s", from)
#define scnprintf		snprintf

static bool verbose;
static unsigned long now_ms;
static unsigned int log_lines;

static __attribute__((format(printf, 1, 2))) int print(const char *fmt, ...)
{
	va_list args;

	log_lines++;
	if (verbose) {
		va_start(args, fmt);
		printf("    [%6lu.%03lu] ", now_ms / 1000, now_ms % 1000);
		vprintf(fmt, args);
		va_end(args);
	}
	return 0;
}

#define dev_info(dev, ...)	((void)(dev), print(__VA_ARGS__))
#define dev_err(dev, ...)	((void)(dev), print(__VA_ARGS__))
#define dev_err_probe(dev, err, ...)	(print(__VA_ARGS__), (err))
#define dev_err_once(dev, ...)						\
	do {								\
		static bool done;					\
		if (!done)						\
			print(__VA_ARGS__);				\
		done = true;						\
	} while (0)

struct ratelimit_state { unsigned long interval, begin; int burst, count; };
#define DEFINE_RATELIMIT_STATE(name, i, b)				\
	struct ratelimit_state name = { .interval = (i), .burst = (b) }

static bool __ratelimit(struct ratelimit_state *rs)
{
	if (!rs->begin || now_ms > rs->begin + rs->interval) {
		rs->begin = now_ms;
		rs->count = 0;
	}
	return rs->count++ < rs->burst;
}

struct work_struct { void (*func)(struct work_struct *work); };
struct delayed_work { struct work_struct work; unsigned long due; };
#define container_of(ptr, type, member)					\
	((type *)((char *)(ptr) - offsetof(type, member)))
#define to_delayed_work(w)	container_of(w, struct delayed_work, work)
#define INIT_DELAYED_WORK(dwork, fn)	((dwork)->work.func = (fn))

static struct delayed_work *waiting;

static void schedule_delayed_work(struct delayed_work *work, unsigned long delay)
{
	if (waiting)
		return;
	waiting = work;
	work->due = now_ms + delay;
}

static void msleep(unsigned int ms)
{
	struct delayed_work *work = waiting;

	now_ms += ms;
	if (work && now_ms >= work->due) {
		waiting = NULL;
		work->work.func(&work->work);
	}
}

#define usleep_range(min, max)	msleep((max) / 1000)

static void check(bool ok, const char *what)
{
	if (!ok) {
		printf("NG %s\n", what);
		exit(1);
	}
}

struct mutex { bool held; };

/* probeは、チップのロックを最初に用意する。 */
static struct mutex *chip_lock;
#define devm_mutex_init(dev, lock)	(chip_lock = chip_lock ?: (lock), 0)

static void mutex_lock(struct mutex *lock)
{
	check(!lock->held, "ロックの取り直し(固まる)");
	lock->held = true;
}

static void mutex_unlock(struct mutex *lock)
{
	check(lock->held, "取っていないロックの解放");
	lock->held = false;
}

struct device_driver {
	const char *name;
	const struct of_device_id *of_match_table;
	bool suppress_bind_attrs;
	int probe_type;
};
struct of_device_id { const char *compatible; };
struct device { void *data; };
struct i2c_client { struct device dev; };
struct i2c_driver {
	int (*probe)(struct i2c_client *client);
	void (*shutdown)(struct i2c_client *client);
	struct device_driver driver;
};
#define builtin_i2c_driver(drv)	static struct i2c_driver *driver = &drv
#define i2c_set_clientdata(c, p)	((c)->dev.data = (p))
#define i2c_get_clientdata(c)	((c)->dev.data)
#define devm_kzalloc(dev, size, flags)	calloc(1, size)

static char *strnstr(const char *text, const char *word, size_t len)
{
	return memmem(text, len, word, strlen(word));
}

/* --- 模型 ------------------------------------------------------------------ */

#define FLASH_SIZE	288	/* EDIDとバージョンの文字列 */

enum fault {
	F_NONE,
	F_REFUSED,	/* 転送が失敗し、チップも受け取っていない */
	F_TAKEN,	/* 転送は失敗と出るが、チップは受け取った */
	F_SHORT,	/* ブロック転送が16バイトで切れ、エラーは出ない */
	F_FLIP,		/* 1ビットが化け、エラーは出ない */
	F_HANG,		/* 電源を切るまで、もう何も答えない */
	F_POWER_CUT,	/* KVMの電源が切れる */
};

static struct model {
	u8 flash[4096];		/* 0x018000からの消去の単位 */
	u8 shown[256];		/* 起動時に読み、PCに見せているEDID */
	u8 id[3], bank, regs[256], fifo[32], out[32];
	unsigned int fifo_len;
	bool write_enabled, rail, hung, pulse;
	unsigned long up_ms, start_ms;	/* 電源を入れた時刻、答えるまでの時間 */
	unsigned long blind_ms;	/* 答えても、フラッシュの窓が定数を返す時間 */
	u8 blind;
	unsigned long settled_ms;	/* 信号が落ち着く時刻 */
	unsigned long counted_ms;	/* 画素の速さを測り終える時刻 */
	u8 signal;
	u16 width, height, htotal, vtotal;
	u32 half_khz;

	/* 数える */
	unsigned long transfers, erases, restarts, bad_cuts;
	/* 壊す */
	enum fault fault;
	unsigned long at, len;
	unsigned int failing_erases;
} m;

static jmp_buf power_cut;

static bool holds(const u8 *flash)
{
	return !memcmp(m.flash, flash, FLASH_SIZE);
}

static enum fault next_fault(void)
{
	unsigned long n = m.transfers++;

	check(chip_lock->held, "ロックなしでチップに触った");
	if (!m.rail || m.hung || now_ms < m.up_ms + m.start_ms)
		return F_REFUSED;
	check(now_ms >= m.up_ms + 300, "電源を入れて300ms以内にチップに触った");
	if (n < m.at || n >= m.at + m.len)
		return F_NONE;
	m.hung = m.fault == F_HANG;
	return m.hung ? F_REFUSED : m.fault;
}

static void command(u8 val)
{
	unsigned int at = (m.regs[0x5b] << 16 | m.regs[0x5c] << 8 |
			   m.regs[0x5d]) - 0x018000;
	u8 done = m.regs[0x5a] & ~val;
	unsigned int i;

	if (done & 0x20)
		m.fifo_len = 0;
	if (done & 0x04)
		m.write_enabled = true;
	if (done & 0x08)
		m.write_enabled = false;
	if (done & 0x01 && m.write_enabled && at < sizeof(m.flash)) {
		if (m.failing_erases)
			m.failing_erases--;
		else
			memset(m.flash, 0xff, sizeof(m.flash));
		m.write_enabled = false;
		m.erases++;
	}
	if (done & 0x10 && at + 32 <= sizeof(m.flash)) {
		if (m.regs[0x5e] == 0xc0 && m.write_enabled) {
			for (i = 0; i < m.fifo_len; i++)
				m.flash[at + i] &= m.fifo[i];
			m.write_enabled = false;
		} else if (m.regs[0x5e] == 0x5f) {
			memcpy(m.out, m.flash + at, 32);
			if (now_ms < m.up_ms + m.blind_ms)
				memset(m.out, m.blind, 32);
		}
	}
}

static int i2c_smbus_write_byte_data(struct i2c_client *client, u8 reg, u8 val)
{
	enum fault fault = next_fault();

	if (fault == F_POWER_CUT) {
		/* 書き込み中のページは、半分だけ残る。 */
		m.fifo_len /= 2;
		if (m.bank == 0x80 && reg == 0x5a)
			command(val);
		longjmp(power_cut, 1);
	}
	if (fault == F_REFUSED)
		return -EIO;
	if (fault == F_FLIP)
		val ^= 0x04;

	if (reg == 0xff) {
		m.bank = val;
	} else if (m.bank == 0x80) {
		if (reg == 0x5a)
			command(val);
		m.regs[reg] = val;
	} else if (m.bank == 0x85 && reg == 0x40 && val == 0x21) {
		m.counted_ms = now_ms + 10;
	}
	return fault == F_TAKEN ? -EIO : 0;
}

static u8 info_register(u8 reg)
{
	u32 count = m.counted_ms && now_ms >= m.counted_ms ? m.half_khz : 0;

	switch (m.bank << 8 | reg) {
	case 0x8100: case 0x8101: case 0x8102:
		return m.id[reg];
	case 0x8108: return 0xee;
	case 0x86a3: return now_ms < m.settled_ms ? 0x11 : m.signal;
	case 0x85f0: return m.height >> 8;
	case 0x85f1: return m.height;
	case 0x85ea: return m.width >> 8;
	case 0x85eb: return m.width;
	case 0xd426: return m.htotal >> 8;
	case 0xd427: return m.htotal;
	case 0xd432: return m.vtotal >> 8;
	case 0xd433: return m.vtotal;
	case 0x8548: return 0xa0 | count >> 16;
	case 0x8549: return count >> 8;
	case 0x854a: return count;
	}
	return 0;
}

static int i2c_smbus_read_byte_data(struct i2c_client *client, u8 reg)
{
	enum fault fault = next_fault();

	if (fault == F_POWER_CUT)
		longjmp(power_cut, 1);
	if (fault == F_REFUSED || fault == F_TAKEN)
		return -EIO;
	return info_register(reg) ^ (fault == F_FLIP ? 0x04 : 0);
}

static int i2c_smbus_write_i2c_block_data(struct i2c_client *client, u8 reg,
					  u8 len, const u8 *data)
{
	enum fault fault = next_fault();

	if (fault == F_POWER_CUT)
		longjmp(power_cut, 1);
	if (fault == F_REFUSED)
		return -EIO;
	if (fault == F_SHORT)
		len = 16;
	if (m.bank == 0x80 && reg == 0x59) {
		memcpy(m.fifo, data, len);
		m.fifo_len = len;
		if (fault == F_FLIP)
			m.fifo[3] ^= 0x04;
	}
	return fault == F_TAKEN ? -EIO : 0;
}

static int i2c_smbus_read_i2c_block_data(struct i2c_client *client, u8 reg,
					 u8 len, u8 *data)
{
	enum fault fault = next_fault();

	if (fault == F_POWER_CUT)
		longjmp(power_cut, 1);
	if (fault == F_REFUSED || fault == F_TAKEN)
		return -EIO;
	if (fault == F_SHORT)
		len = 16;
	memcpy(data, m.out, len);
	if (fault == F_FLIP)
		data[3] ^= 0x04;
	return len;
}

/* --- GPIOと割り込み -------------------------------------------------------- */

struct gpio_desc { const char *name; int value; };
struct gpio_descs { unsigned int ndescs; struct gpio_desc *desc[2]; };
enum { GPIOD_IN, GPIOD_OUT_HIGH };

static struct gpio_desc pins[] = {
	{ "interrupt" }, { "hdmi-power" }, { "power" }, { "loopout" },
	{ "loopout" }, { "hdmi-rx-detect" }, { "hdmi-tx-detect" },
};
/* 書く前と書いたあと。バージョンの文字列は同じ。 */
static u8 old_flash[FLASH_SIZE], new_flash[FLASH_SIZE];
static const char version[] = "NanoKVM_Pro (ATX-X) TEST0000\n";

static struct gpio_desc *pin(const char *name)
{
	unsigned int i;

	for (i = 0; strcmp(pins[i].name, name); i++)
		;
	return &pins[i];
}

static void gpiod_set_value_cansleep(struct gpio_desc *desc, int value)
{
	if (desc != pin("power") || desc->value == value) {
		desc->value = value;
		return;
	}
	desc->value = value;
	m.rail = value;
	m.pulse = true;
	if (value) {
		m.up_ms = now_ms;
		memcpy(m.shown, m.flash, sizeof(m.shown));
		return;
	}
	m.restarts++;
	if (!holds(old_flash) && !holds(new_flash))
		m.bad_cuts++;
	m.hung = m.write_enabled = false;
	m.bank = 0;
	memset(m.regs, 0, sizeof(m.regs));
}

static int gpiod_get_value_cansleep(struct gpio_desc *desc)
{
	return desc->value;
}

static struct gpio_desc *devm_gpiod_get(struct device *dev, const char *name,
					int flags)
{
	if (flags == GPIOD_OUT_HIGH)
		gpiod_set_value_cansleep(pin(name), 1);
	return pin(name);
}

static struct gpio_descs *devm_gpiod_get_array(struct device *dev,
					       const char *name, int flags)
{
	static struct gpio_descs descs = { 2, { &pins[3], &pins[4] } };

	pins[3].value = pins[4].value = flags == GPIOD_OUT_HIGH;
	return &descs;
}

typedef irqreturn_t (*irq_handler_t)(int irq, void *data);
static irq_handler_t irq_thread;
static void *irq_data;

#define gpiod_to_irq(desc)	1

static int devm_request_threaded_irq(struct device *dev, int irq,
				     irq_handler_t handler,
				     irq_handler_t thread, unsigned long flags,
				     const char *name, void *data)
{
	check(handler(irq, data) == IRQ_WAKE_THREAD, "割り込みがスレッドを起こさない");
	irq_thread = thread;
	irq_data = data;
	return 0;
}

static void deliver_pulses(void)
{
	while (irq_thread && m.pulse) {
		m.pulse = false;
		irq_thread(1, irq_data);
	}
}

/* --- /proc ------------------------------------------------------------------ */

struct inode { void *data; };
struct seq_file { void *private; char buf[512]; size_t len; };
struct file {
	struct inode *inode;
	int (*show)(struct seq_file *m, void *unused);
	struct seq_file seq;
};
struct proc_ops {
	int (*proc_open)(struct inode *inode, struct file *file);
	ssize_t (*proc_read)(struct file *file, char *buf, size_t count,
			     loff_t *pos);
	ssize_t (*proc_write)(struct file *file, const char *buf, size_t count,
			      loff_t *pos);
	loff_t (*proc_lseek)(struct file *file, loff_t offset, int whence);
	int (*proc_release)(struct inode *inode, struct file *file);
};
struct proc_dir_entry {
	const char *name;
	umode_t mode;
	const struct proc_ops *ops;
	struct inode inode;
} files[16];
static unsigned int files_len;

#define file_inode(file)	((file)->inode)
#define pde_data(inode)		((inode)->data)
#define seq_lseek		NULL
#define default_llseek		NULL
#define single_release		NULL
#define proc_mkdir(name, parent)	(files_len = 0, &files[0])
#define proc_remove(dir)

static struct proc_dir_entry *proc_create_data(const char *name, umode_t mode,
					       struct proc_dir_entry *dir,
					       const struct proc_ops *ops,
					       void *data)
{
	files[files_len] = (struct proc_dir_entry){ name, mode, ops, { data } };
	return &files[files_len++];
}

static int single_open(struct file *file,
		       int (*show)(struct seq_file *m, void *unused), void *data)
{
	file->show = show;
	file->seq.private = data;
	return 0;
}

static ssize_t simple_read_from_buffer(char *to, size_t count, loff_t *pos,
				       const void *from, size_t available)
{
	if ((size_t)*pos >= available)
		return 0;
	if (count > available - *pos)
		count = available - *pos;
	memcpy(to, (const char *)from + *pos, count);
	*pos += count;
	return count;
}

static ssize_t seq_read(struct file *file, char *buf, size_t count, loff_t *pos)
{
	if (!*pos)
		file->show(&file->seq, NULL);
	return simple_read_from_buffer(buf, count, pos, file->seq.buf,
				       file->seq.len);
}

static void seq_write(struct seq_file *seq, const void *data, size_t len)
{
	memcpy(seq->buf + seq->len, data, len);
	seq->len += len;
}

#define seq_puts(seq, text)	seq_write(seq, text, strlen(text))
#define seq_printf(seq, ...)						\
	((seq)->len += snprintf((seq)->buf + (seq)->len, 64, __VA_ARGS__))

static int copy_from_user(void *to, const void *from, size_t len)
{
	memcpy(to, from, len);
	return 0;
}

static int kstrtobool_from_user(const char *buf, size_t count, bool *res)
{
	if (count && (*buf == '1' || !strncmp(buf, "on", 2)))
		*res = true;
	else if (count && (*buf == '0' || !strncmp(buf, "of", 2)))
		*res = false;
	else
		return -EINVAL;
	return 0;
}

#include "lt6911-manage.c"

/* --- 使う人の代わり -------------------------------------------------------- */

static struct i2c_client client;
static struct lt6911 *lt;

static struct file open_file(const char *name)
{
	struct file file = { };
	unsigned int i;

	for (i = 0; i < files_len && strcmp(files[i].name, name); i++)
		;
	check(i < files_len, name);
	file.inode = &files[i].inode;
	if (files[i].ops->proc_open)
		files[i].ops->proc_open(file.inode, &file);
	return file;
}

static const struct proc_ops *ops_of(const char *name)
{
	unsigned int i;

	for (i = 0; strcmp(files[i].name, name); i++)
		;
	return files[i].ops;
}

/* catと同じで、終わりまで読む。 */
static size_t get(const char *name, void *buf, size_t size)
{
	struct file file = open_file(name);
	loff_t pos = 0;
	size_t len = 0;
	ssize_t n;

	do {
		n = ops_of(name)->proc_read(&file, (char *)buf + len,
					    size - len, &pos);
		check(n >= 0, name);
		len += n;
	} while (n);
	return len;
}

static bool reads(const char *name, const char *want)
{
	char text[512];
	size_t len = get(name, text, sizeof(text) - 1);

	text[len] = '\0';
	return !strcmp(text, want);
}

static int put(const char *name, const void *data, size_t len)
{
	struct file file = open_file(name);
	loff_t pos = 0;
	ssize_t ret;

	if (!ops_of(name)->proc_write)
		return -EIO;
	ret = ops_of(name)->proc_write(&file, data, len, &pos);
	check(!chip_lock->held, "ロックを持ったまま戻った");
	return ret == (ssize_t)len ? 0 : ret;
}

#define put_text(name, text)	put(name, text, strlen(text))

/* 本体の電源を入れる。模型のフラッシュは残る。 */
static void boot(void)
{
	unsigned int i;

	free(lt);
	waiting = NULL;
	irq_thread = NULL;
	for (i = 0; i < ARRAY_SIZE(pins); i++)
		pins[i].value = 0;
	m.rail = m.hung = m.write_enabled = false;
	m.fault = F_NONE;
	m.len = 0;
	now_ms += 5000;
	chip_lock = NULL;
	check(!driver->probe(&client), "probeが失敗した");
	lt = i2c_get_clientdata(&client);
	deliver_pulses();
	m.transfers = m.erases = m.restarts = m.bad_cuts = 0;
}

static void source(u8 signal, u16 width, u16 height, u16 htotal, u16 vtotal,
		   u32 half_khz)
{
	m.counted_ms = 0;
	m.signal = signal;
	m.width = width;
	m.height = height;
	m.htotal = htotal;
	m.vtotal = vtotal;
	m.half_khz = half_khz;
	m.pulse = true;
	deliver_pulses();
}

#define SOURCE_1080P60	0x55, 1920, 1080, 2200, 1125, 74250
#define SOURCE_1440P60	0x55, 2560, 1440, 2720, 1481, 120750
#define SOURCE_NONE	0x88, 0, 0, 0, 0, 0

static void fresh(void)
{
	memset(&m, 0, sizeof(m));
	memset(m.flash, 0xff, sizeof(m.flash));
	memcpy(m.flash, old_flash, FLASH_SIZE);
	memcpy(m.id, "\x17\x04\x83", 3);
	m.signal = 0x88;
	boot();
}

static void make_edid(u8 *edid, u8 seed)
{
	unsigned int i;

	for (i = 0; i < 256; i++)
		edid[i] = i * 7 + seed;
	memcpy(edid, "\x00\xff\xff\xff\xff\xff\xff\x00", 8);
	for (edid[127] = edid[255] = i = 0; i < 127; i++) {
		edid[127] -= edid[i];
		edid[255] -= edid[128 + i];
	}
}

/* --- 試すこと -------------------------------------------------------------- */

static void test_reading(void)
{
	u8 buf[512];
	int i;

	fresh();
	for (i = 0; i < 100; i++) {
		check(get("edid", buf, sizeof(buf)) == 256 &&
		      !memcmp(buf, old_flash, 256), "edidの内容");
		check(get("edid_snapshot", buf, sizeof(buf)) == 256 &&
		      !memcmp(buf, old_flash, 256), "edid_snapshotの内容");
		check(reads("version", version), "versionの内容");
	}
	check(!m.transfers && !m.restarts, "読むだけでチップに触った");
	check(put("edid_snapshot", new_flash, 256) == -EIO,
	      "edid_snapshotに書けた");
	puts("ok 読むだけなら、チップに触らず再起動もしない");
}

static bool input_is(const char *status, const char *width, const char *height,
		     const char *fps)
{
	return reads("status", status) && reads("width", width) &&
	       reads("height", height) && reads("fps", fps);
}

static void old_size_shown(struct work_struct *work)
{
	check(reads("width", "1920\n"), "読み直すまでに、前の大きさを消した");
}

static void test_input(void)
{
	static struct delayed_work look = { { old_size_shown } };
	unsigned long places;
	unsigned int i, lines;

	fresh();
	check(reads("status", "disappear\n") && reads("width", "0\n"),
	      "信号なしの表示");
	check(!put_text("status", "ok") && reads("status", "disappear\n"),
	      "信号がないのにstableになった");

	m.transfers = 0;
	source(SOURCE_1080P60);
	places = m.transfers;
	check(input_is("new res\n", "1920\n", "1080\n", "60\n"), "1080p60");
	check(!m.regs[0xee], "レジスターを開けたままにした");
	check(put_text("status", "xx") == -EINVAL &&
	      put_text("status", "o") == -EINVAL &&
	      reads("status", "new res\n"), "でたらめなstatusを受け取った");
	check(!put_text("status", "ok\n") && reads("status", "stable\n"),
	      "okでstableにならない");

	/* 同じ信号のパルスが何度来ても、記録は増えない。 */
	lines = log_lines;
	for (i = 0; i < 50; i++)
		source(SOURCE_1080P60);
	check(log_lines == lines, "同じ信号を何度も記録した");
	source(SOURCE_1440P60);
	check(log_lines == lines + 1 && reads("width", "2560\n"), "1440p60");
	source(SOURCE_NONE);
	check(log_lines == lines + 2 && reads("status", "disappear\n") &&
	      reads("fps", "0\n"), "信号が消えた");

	/* 接触の悪いケーブル: 毎秒1回の変化が1時間続く。最後の行は正しい。 */
	msleep(600001);
	lines = log_lines;
	for (i = 0; i < 1800; i++) {
		source(SOURCE_1080P60);
		msleep(1000);
		source(SOURCE_NONE);
		msleep(1000);
	}
	source(SOURCE_1440P60);
	check(log_lines - lines <= 7 * 30 &&
	      strcmp(lt->logged, "2560x1440 at 60 Hz"), "記録があふれる");
	msleep(600001);
	check(log_lines - lines <= 7 * 30 + 1 &&
	      !strcmp(lt->logged, "2560x1440 at 60 Hz"),
	      "変化が収まっても、古い入力が記録に残る");

	/* 落ち着かない信号は、読み直した結果だけを記録する。 */
	msleep(600001);
	lines = log_lines;
	source(0x11, 0, 0, 0, 0, 0);
	check(reads("status", "unknown\n") && log_lines == lines + 1 &&
	      !strcmp(lt->logged, "unknown"), "落ち着かない信号");
	/* 3秒後に落ち着く。割り込みは、もう来ない。 */
	m.settled_ms = now_ms + 3000;
	source(SOURCE_1080P60);
	check(input_is("new res\n", "1920\n", "1080\n", "60\n"),
	      "あとから落ち着いた信号");
	/* 大きさがなければ使えない。速さは、なくても映せる。 */
	for (i = 0; i < 5; i++) {
		source(0x55, i == 0 ? 0 : 1920, i == 1 ? 0 : 1080,
		       i == 2 ? 0 : 2200, i == 3 ? 0 : 1125, i == 4 ? 0 : 74250);
		check(i < 2 ? input_is("unknown\n", "0\n", "0\n", "0\n") :
		      input_is("new res\n", "1920\n", "1080\n", "0\n"),
		      "大きさか速さのない信号");
	}

	/* 大きさを正しく読めない信号のための、カーネルの引数。 */
	force_width = 1280;
	force_height = 720;
	source(SOURCE_1080P60);
	check(input_is("new res\n", "1280\n", "720\n", "30\n"), "決めた大きさ");
	force_height = 0;
	source(SOURCE_1080P60);
	check(reads("width", "1920\n"), "片方だけ決めた大きさ");
	force_width = 0;

	/* 転送が1つ失敗しても、1秒後に読み直す。違う大きさは見せない。 */
	for (i = 0; i < places; i++) {
		m.fault = F_REFUSED;
		m.at = m.transfers + i;
		m.len = 1;
		schedule_delayed_work(&look, 500);
		source(SOURCE_1080P60);
		check(input_is("new res\n", "1920\n", "1080\n", "60\n"),
		      "転送1つの失敗で、信号を失うか間違えた");
	}
	m.at = m.transfers;
	m.len = 1000000;
	source(SOURCE_1080P60);
	check(input_is("unknown\n", "0\n", "0\n", "0\n"), "答えないチップの信号");
	puts("ok 入力の変化は1行ずつ記録し、1時間続く接触不良でもあふれない");
}

static void test_power(void)
{
	static const char *const rails[] = { "power", "hdmi_power",
					     "loopout_power" };
	unsigned int i;
	u8 buf[512];

	fresh();
	for (i = 0; i < ARRAY_SIZE(rails); i++)
		check(reads(rails[i], "on\n") &&
		      put_text(rails[i], "maybe") == -EINVAL &&
		      reads(rails[i], "on\n") && !put_text(rails[i], "off") &&
		      reads(rails[i], "off\n") && !put_text(rails[i], "on") &&
		      reads(rails[i], "on\n"), rails[i]);
	source(SOURCE_1080P60);
	check(!put_text("power", "off") && reads("power", "off\n") && !m.rail,
	      "powerを切れない");
	deliver_pulses();
	check(reads("status", "disappear\n") && reads("width", "0\n"),
	      "切ったあとの表示");

	/* 止めている間もEDIDは変えられ、そのあとも止まったまま。 */
	check(!put("edid", new_flash, 256) && holds(new_flash) && !m.rail,
	      "止めている間の書き込み");
	deliver_pulses();
	check(get("edid", buf, sizeof(buf)) == 256 && !m.rail,
	      "読むだけで起きた");
	check(!put_text("power", "on") && m.rail, "powerを入れられない");
	deliver_pulses();
	check(reads("status", "new res\n") && !memcmp(m.shown, new_flash, 256),
	      "入れ直したあとの信号とEDID");

	check(!put_text("hdmi_power", "0") && !pins[1].value &&
	      !put_text("hdmi_power", "1") && pins[1].value, "hdmi_power");
	check(!put_text("loopout_power", "0") && !pins[3].value &&
	      !pins[4].value && !put_text("loopout_power", "1") && pins[3].value &&
	      pins[4].value, "loopout_power");
	pins[5].value = 1;
	check(reads("hdmi_rx_status", "access\n") &&
	      reads("hdmi_tx_status", "extract\n"), "接続の表示");
	puts("ok 電源の3つのファイル、止めている間のEDIDの変更");
}

static void test_edid_write(void)
{
	u8 bad[257];
	u8 buf[512];

	fresh();
	memcpy(bad, new_flash, 256);
	check(put("edid", bad, 0) == -EINVAL && put("edid", bad, 128) == -EINVAL &&
	      put("edid", bad, 257) == -EINVAL, "長さの違うEDIDを受け取った");
	bad[20]++;
	check(put("edid", bad, 256) == -EINVAL, "合計の合わないEDIDを受け取った");
	bad[20]--;
	bad[200]++;
	check(put("edid", bad, 256) == -EINVAL, "後半の合計の合わないEDIDを受け取った");
	bad[200]--;
	bad[0] = 1;
	bad[127]--;
	check(put("edid", bad, 256) == -EINVAL, "先頭の違うEDIDを受け取った");
	check(!m.transfers && !m.restarts, "断る前にチップに触った");

	check(!put("edid", new_flash, 256) && holds(new_flash) && m.erases == 1 &&
	      m.restarts == 1 && !memcmp(m.shown, new_flash, 256),
	      "EDIDの書き込み");
	check(get("edid", buf, sizeof(buf)) == 256 &&
	      !memcmp(buf, new_flash, 256), "書いたEDIDが読めない");
	check(!put("edid", new_flash, 256) && m.erases == 1 && m.restarts == 2,
	      "同じEDIDでフラッシュを消した");
	m.fault = F_REFUSED;
	m.at = m.transfers + 100;
	m.len = 1;
	check(put("edid", old_flash, 256) == -EIO && m.erases == 1 &&
	      holds(new_flash), "読めないチップを消した");
	puts("ok 壊れたEDIDはチップに触る前に断り、同じEDIDでは消去しない");
}

static void test_version_write(void)
{
	u8 damaged[32];

	fresh();
	check(put_text("version", "NanoKVM_Pro (ATX-B) other") == -EPERM &&
	      holds(old_flash), "正しい文字列を書き換えられた");
	check(put("version", new_flash, 33) == -EINVAL &&
	      put("version", version, 0) == -EINVAL, "長さの違う文字列を受け取った");

	/* 空と、途中で切れた書き込みの残り */
	memset(damaged, 0xff, sizeof(damaged));
	for (int i = 0; i < 2; i++) {
		fresh();
		memcpy(m.flash + 256, damaged, 32);
		boot();
		check(reads("version", i ? "NanoKVM_" : "unknown\n") &&
		      !m.transfers, "壊れた文字列の表示");
		check(!put_text("version", "nonsense") &&
		      !(i ? put_text("version", version) :
			    put("version", old_flash + 256, 32)) &&
		      holds(old_flash) && reads("version", version),
		      "文字列を戻せない");
		check(put_text("version", version) == -EPERM, "二度目を受け取った");
		memcpy(damaged, version, 8);
	}
	puts("ok versionは、印のない文字列だけを置き換える");
}

static void test_late_start(void)
{
	u8 buf[512];
	unsigned int i, lines;

	/* 少し遅いだけなら、起動のときに読む。 */
	fresh();
	m.start_ms = 500;
	boot();
	check(reads("version", version) && !m.transfers, "少し遅いチップ");

	/* 起動のときには答えず、あとから答える。 */
	for (i = 0; i < 2; i++) {
		fresh();
		m.start_ms = 20000;
		lines = log_lines;
		boot();
		check(log_lines > lines, "答えないチップを記録していない");
		check(get("edid", buf, sizeof(buf)) == 0 &&
		      reads("version", "unknown\n"), "知らないEDIDを見せた");
		msleep(60000);
		check((i || reads("version", version)) &&
		      get("edid_snapshot", buf, sizeof(buf)) == 256 &&
		      !memcmp(buf, old_flash, 256) && !m.restarts,
		      "あとから読めない");
		check(!m.regs[0xee], "レジスターを開けたままにした");
	}

	/* 止めている間は、読むために起こさない。 */
	fresh();
	m.start_ms = 20000;
	boot();
	put_text("power", "0");
	check(reads("version", "unknown\n") && !m.rail &&
	      put_text("version", "x") == -EIO, "止めている間に起こした");

	/* 別のチップ: 消さない。記録は1行だけ。 */
	for (i = 0; i < 3; i++) {
		fresh();
		m.id[i] ^= 0x20;
		boot();
		lines = log_lines;
		check(reads("version", "unknown\n") &&
		      reads("version", "unknown\n"), "別のチップの文字列");
		check(put("edid", new_flash, 256) == -ENODEV &&
		      put_text("version", "x") == -ENODEV && !m.erases &&
		      holds(old_flash) && log_lines == lines,
		      "別のチップを消した");
	}
	puts("ok 起動時に答えなければ、最初に使うときに読む。別のチップは消さない");
}

/* 電源を入れてしばらく、フラッシュの窓が定数を返す。空と間違えて、文字列を消さない。 */
static void test_blind_start(void)
{
	int i;

	for (i = 0; i < 8; i++) {
		fresh();
		m.blind_ms = 900;
		m.blind = i & 1 ? 0xff : 0;
		boot();
		check(reads("version", "unknown\n"),
		      "窓の定数を文字列として見せた");
		if (i & 2)
			put_text("power", "off");
		if (i & 4)
			check(put_text("version", "x") == -EPERM &&
			      holds(old_flash), "見えない文字列を書き換えた");
		check(!put("edid", new_flash, 256) && holds(new_flash),
		      "見えない文字列を、EDIDの変更で失った");
	}
	fresh();
	m.blind_ms = 900;
	boot();
	msleep(1000);
	check(reads("version", version) && !m.restarts, "あとから読めない");
	puts("ok フラッシュが読めるようになる前でも、文字列を失わない");
}

struct tally { unsigned long runs, new, old, lost, healed, wrong, bad_cuts; };

/* at番目の転送から壊しながら、EDIDを書く。 */
static void write_with_fault(struct tally *t, enum fault fault, unsigned long at,
			     unsigned long len, unsigned int failing_erases)
{
	u8 shown[512];
	size_t shown_len;
	int ret;

	fresh();
	m.fault = fault;
	m.at = at;
	m.len = len;
	m.failing_erases = failing_erases;
	ret = put("edid", new_flash, 256);
	shown_len = get("edid", shown, sizeof(shown));
	check(!shown_len || !memcmp(shown, m.flash, 256), "edidが実物と違う");

	t->runs++;
	t->bad_cuts += m.bad_cuts;
	if (!ret && holds(new_flash)) {
		t->new++;
	} else if (!ret) {
		t->wrong++;
	} else if (holds(old_flash)) {
		t->old++;
	} else {
		t->lost++;
		/* I2Cが直り、使う人がもう一度書く。 */
		m.fault = F_NONE;
		m.hung = false;
		m.failing_erases = 0;
		if (!put("edid", new_flash, 256) && holds(new_flash) &&
		    get("edid", shown, sizeof(shown)) == 256)
			t->healed++;
	}
}

static void test_faults(void)
{
	static const struct {
		const char *name;
		enum fault fault;
		unsigned long len;
		unsigned int failing_erases;
	} cases[] = {
		{ "1 refused", F_REFUSED, 1, 0 },
		{ "1 taken, reported as failed", F_TAKEN, 1, 0 },
		{ "1 block cut short", F_SHORT, 1, 0 },
		{ "1 bit flipped", F_FLIP, 1, 0 },
		{ "3 in a row refused", F_REFUSED, 3, 0 },
		{ "5 in a row refused", F_REFUSED, 5, 0 },
		{ "50 in a row refused", F_REFUSED, 50, 0 },
		{ "hangs until its power is cut", F_HANG, 1, 0 },
		{ "bus dead from here on", F_REFUSED, -1UL / 2, 0 },
		{ "first erase does nothing", F_NONE, 1, 1 },
		{ "first erase does nothing, 1 refused", F_REFUSED, 1, 1 },
	};
	unsigned long total, at;
	unsigned int i;

	fresh();
	put("edid", new_flash, 256);
	total = m.transfers;
	printf("   EDIDの書き込み%lu転送の、すべての場所で壊す\n", total);
	printf("   %-36s %5s %5s %5s %5s %6s %5s %8s\n", "", "runs", "new", "old",
	       "lost", "healed", "wrong", "bad cuts");
	for (i = 0; i < ARRAY_SIZE(cases); i++) {
		struct tally t = { };

		for (at = 0; at < total; at++)
			write_with_fault(&t, cases[i].fault, at, cases[i].len,
					 cases[i].failing_erases);
		printf("   %-36s %5lu %5lu %5lu %5lu %6lu %5lu %8lu\n",
		       cases[i].name, t.runs, t.new, t.old, t.lost, t.healed,
		       t.wrong, t.bad_cuts);
		check(!t.wrong, "書けていないのに成功と答えた");
		check(t.healed == t.lost, "次の書き込みで直らない");
		check(cases[i].len > 5 || !t.lost, "短い失敗でEDIDを失った");
		check(cases[i].len > 1 || cases[i].failing_erases ||
		      cases[i].fault == F_HANG || !t.bad_cuts,
		      "転送1つの失敗で、書きかけのまま電源を切った");
	}
	puts("ok 転送の失敗では、成功と偽らず、失ったEDIDは次の書き込みで戻る");
}

/* 起動時の読み取り: 1つの転送が壊れても、違う内容を覚えない。 */
static void test_loading(void)
{
	unsigned long at, places = 0;
	enum fault fault;

	fresh();
	mutex_lock(chip_lock);
	m.transfers = 0;
	lt6911_flash_load(lt);
	places = m.transfers;
	mutex_unlock(chip_lock);
	for (fault = F_REFUSED; fault <= F_HANG; fault++) {
		for (at = 0; at < places; at++) {
			fresh();
			memset(&lt->flash, 0, sizeof(lt->flash));
			m.fault = fault;
			m.at = at;
			m.len = 1;
			mutex_lock(chip_lock);
			lt6911_flash_load(lt);
			mutex_unlock(chip_lock);
			check(!lt6911_flash_known(lt) ||
			      !memcmp(&lt->flash, old_flash, FLASH_SIZE),
			      "化けた内容を覚えた");
		}
	}
	printf("ok 読み取り%lu転送のどこが壊れても、化けた内容を覚えない\n", places);
}

/* 書き込みの途中で電源が切れる。インストーラーの控えから、必ず元に戻せる。 */
static void test_power_cut(void)
{
	static unsigned long at, both;	/* longjmpをまたぐ */
	unsigned long total;
	u8 buf[512];

	fresh();
	put("edid", new_flash, 256);
	total = m.transfers;
	for (at = 0; at < total; at++) {
		fresh();
		m.fault = F_POWER_CUT;
		m.at = at;
		m.len = 1;
		if (!setjmp(power_cut))
			put("edid", new_flash, 256);
		boot();
		check(get("edid", buf, sizeof(buf)) == 256 &&
		      !memcmp(buf, m.flash, 256), "起動後のedidが実物と違う");
		if (memcmp(m.flash + 256, old_flash + 256, 32)) {
			both++;
			check(!put_text("version", version), "versionを戻せない");
		}
		check(!put("edid", old_flash, 256) && holds(old_flash) &&
		      !memcmp(m.shown, old_flash, 256), "EDIDを戻せない");
	}
	printf("ok 書き込み中の電源断%lu通り: 控えから必ず戻る(versionも消えるのは%lu通り)\n",
	       total, both);
}

static void test_shutdown(void)
{
	fresh();
	driver->shutdown(&client);
	check(chip_lock->held, "再起動が書き込みを待たない");
	puts("ok 本体の再起動は、書き込みが終わるのを待つ");
}

int main(int argc, char **argv)
{
	verbose = argc > 1;
	memset(old_flash, 0xff, FLASH_SIZE);
	memcpy(old_flash + 256, version, strlen(version));
	memcpy(new_flash, old_flash, FLASH_SIZE);
	make_edid(old_flash, 1);
	make_edid(new_flash, 5);

	test_reading();
	test_input();
	test_power();
	test_edid_write();
	test_version_write();
	test_late_start();
	test_blind_start();
	test_loading();
	test_faults();
	test_power_cut();
	test_shutdown();
	return 0;
}
