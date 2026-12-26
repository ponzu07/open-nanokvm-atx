// SPDX-License-Identifier: GPL-2.0
// Changed for open-nanokvm-atx, December 2026.
/*
 * Lontium LT6911UXC HDMI-to-CSI-2 bridge on the Sipeed NanoKVM-Pro.
 *
 * The bridge's CSI-2 output belongs to the capture drivers. This one powers the
 * bridge and the LT86102UXE splitter in front of it, tells what the source is
 * sending, and changes the EDID in the bridge's flash.
 *
 * The files in /proc/lt6911_info are those of the vendor's driver, because its
 * server and other programs use them:
 *
 *   status          "new res", "stable", "disappear" or "unknown". Whoever
 *                   captures writes "ok" when it has taken in a "new res", and
 *                   that makes it "stable".
 *   width, height, fps   0 without a signal
 *   hdmi_rx_status  "access" or "extract": the splitter's output to the bridge
 *   hdmi_tx_status  the same for the monitor
 *   power           "on" or "off": the bridge
 *   hdmi_power      the splitter
 *   loopout_power   the output to the monitor
 *   edid            256 bytes; a write changes the flash and restarts the bridge
 *   edid_snapshot   the same, only for reading
 *   version         the board's version string; a write is only taken while the
 *                   stored one is damaged
 *
 * Based on the open-nanokvm-pro driver, a port of the vendor's 4.19
 * drivers/misc/lt6911_manage.c v0.0.32 (GPL-2.0).
 *
 * Copyright (c) 2026 the open-nanokvm-pro contributors.
 */

#include <linux/delay.h>
#include <linux/gpio/consumer.h>
#include <linux/i2c.h>
#include <linux/interrupt.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/proc_fs.h>
#include <linux/ratelimit.h>
#include <linux/seq_file.h>
#include <linux/string.h>
#include <linux/string_choices.h>
#include <linux/uaccess.h>
#include <linux/workqueue.h>

/*
 * The LT6911UXC presents one 8-bit register window per bank and switches
 * banks through register 0xff.
 */
#define LT6911_REG_BANK			0xff

#define LT6911_BANK_SYS			0x80
#define LT6911_BANK_SYS3		0x81	/* chip ID, flash handshake */
#define LT6911_BANK_CSI			0x85	/* CSI-side timing info */
#define LT6911_BANK_HDMI		0x86	/* HDMI-side signal info */
#define LT6911_BANK_SYS2		0x90	/* watchdog */
#define LT6911_BANK_CSI_TOTAL		0xd4	/* CSI H/V totals */

/* Bank 0x80. */
#define LT6911_SYS_ENABLE		0xee	/* 1 = registers live */

/* Bank 0x81. */
#define LT6911_SYS3_CHIP_ID		0x00	/* 0x00..0x02 = 17 04 83 */
#define LT6911_SYS3_FLASH_ACK		0x08

/* Bank 0x86. */
#define LT6911_HDMI_ENABLE		0xee
#define LT6911_HDMI_SIGNAL		0xa3
#define LT6911_HDMI_SIGNAL_STABLE	0x55
#define LT6911_HDMI_SIGNAL_GONE		0x88

/* Bank 0x85. */
#define LT6911_CSI_MEASURE		0x40
#define LT6911_CSI_MEASURE_START	0x21
#define LT6911_CSI_HALF_PCLK		0x48	/* 0x48..0x4a, big endian */
#define LT6911_CSI_VACTIVE		0xf0	/* 0xf0..0xf1, big endian */
#define LT6911_CSI_HACTIVE		0xea	/* 0xea..0xeb, big endian */

/* Bank 0x90. */
#define LT6911_SYS2_WATCHDOG		0x10

/* Bank 0xd4. */
#define LT6911_TOTAL_HTOTAL		0x26	/* 0x26..0x27, big endian */
#define LT6911_TOTAL_VTOTAL		0x32	/* 0x32..0x33, big endian */

#define LT6911_EDID_SIZE		256
#define LT6911_VERSION_SIZE		32
#define LT6911_FLASH_PAGE		32	/* also I2C_SMBUS_BLOCK_MAX */

/*
 * The EDID and the version string share one erase unit of the bridge's flash,
 * so they are always written together.
 */
struct lt6911_flash {
	u8 edid[LT6911_EDID_SIZE];		/* 0x018000 */
	u8 version[LT6911_VERSION_SIZE];	/* 0x018100, 0xff or 0 at the end */
};

struct lt6911_mode {
	u16 width;
	u16 height;
	u16 fps;
};

struct lt6911 {
	struct i2c_client *client;
	struct gpio_desc *power;
	struct gpio_desc *splitter;
	struct gpio_desc *rx_detect;
	struct gpio_desc *tx_detect;
	struct gpio_descs *loopout;

	/*
	 * Held for every access to the bridge and every switch of a rail: the
	 * bank register is shared by all accesses, and a power cut during a
	 * flash write would lose the EDID and the version string.
	 */
	struct mutex chip_lock;
	bool power_on;
	bool splitter_on;
	bool loopout_on;
	struct lt6911_flash flash;	/* what this driver last saw whole */
	bool flash_live;		/* the bridge still holds it */

	struct mutex mode_lock;	/* protects what follows; taken last */
	struct lt6911_mode mode;
	const char *status;
	char logged[32];	/* the input as last written to the log */

	struct delayed_work log_again;
};

/*
 * For a source whose size the bridge gets wrong. Used from the next signal
 * change on.
 */
static ushort force_width;
module_param(force_width, ushort, 0644);
static ushort force_height;
module_param(force_height, ushort, 0644);
static ushort force_fps = 30;
module_param(force_fps, ushort, 0644);

/* --- chip access --------------------------------------------------------- */

static int lt6911_write(struct lt6911 *lt, u8 bank, u8 reg, u8 val)
{
	return i2c_smbus_write_byte_data(lt->client, LT6911_REG_BANK, bank) ?:
	       i2c_smbus_write_byte_data(lt->client, reg, val);
}

static int lt6911_read(struct lt6911 *lt, u8 bank, u8 reg, u8 *val)
{
	int ret;

	ret = i2c_smbus_write_byte_data(lt->client, LT6911_REG_BANK, bank) ?:
	      i2c_smbus_read_byte_data(lt->client, reg);
	if (ret < 0)
		return ret;

	*val = ret;
	return 0;
}

static int lt6911_write_block(struct lt6911 *lt, u8 bank, u8 reg,
			      const u8 *data, u8 len)
{
	return i2c_smbus_write_byte_data(lt->client, LT6911_REG_BANK, bank) ?:
	       i2c_smbus_write_i2c_block_data(lt->client, reg, len, data);
}

static int lt6911_read_block(struct lt6911 *lt, u8 bank, u8 reg, u8 *data,
			     u8 len)
{
	int ret;

	ret = i2c_smbus_write_byte_data(lt->client, LT6911_REG_BANK, bank) ?:
	      i2c_smbus_read_i2c_block_data(lt->client, reg, len, data);
	if (ret < 0)
		return ret;

	return ret == len ? 0 : -EIO;
}

struct lt6911_regval {
	u8 reg;
	u8 val;
};

/* Play a register sequence into bank 0x80. */
static int lt6911_write_sys_seq(struct lt6911 *lt,
				const struct lt6911_regval *seq, size_t n)
{
	size_t i;
	int ret;

	for (i = 0; i < n; i++) {
		ret = lt6911_write(lt, LT6911_BANK_SYS, seq[i].reg,
				   seq[i].val);
		if (ret)
			return ret;
	}

	return 0;
}

/*
 * Open the registers. The bridge has its own watchdog that reloads its firmware
 * if the host stops talking to it. Reading the info registers takes long enough
 * to trip it, so the vendor turns it off before every poll and never turns it
 * back on.
 */
static int lt6911_enable(struct lt6911 *lt)
{
	return lt6911_write(lt, LT6911_BANK_SYS, LT6911_SYS_ENABLE, 0x01) ?:
	       lt6911_write(lt, LT6911_BANK_SYS2, LT6911_SYS2_WATCHDOG, 0x00);
}

static int lt6911_disable(struct lt6911 *lt)
{
	return lt6911_write(lt, LT6911_BANK_SYS, LT6911_SYS_ENABLE, 0x00);
}

static int lt6911_check_chip_id(struct lt6911 *lt)
{
	unsigned int i;
	u8 id[3];
	int ret;

	ret = lt6911_enable(lt);
	if (ret)
		return ret;

	for (i = 0; i < ARRAY_SIZE(id); i++) {
		ret = lt6911_read(lt, LT6911_BANK_SYS3,
				  LT6911_SYS3_CHIP_ID + i, &id[i]);
		if (ret)
			return ret;
	}

	if (id[0] != 0x17 || id[1] != 0x04 || id[2] != 0x83) {
		dev_err_once(&lt->client->dev,
			     "not an LT6911UXC: ID %02x %02x %02x\n", id[0],
			     id[1], id[2]);
		return -ENODEV;
	}

	return 0;
}

/*
 * The bridge needs a moment without power to start afresh, and must be left
 * alone while it starts.
 */
static void lt6911_rail(struct lt6911 *lt, bool on)
{
	gpiod_set_value_cansleep(lt->power, on);
	msleep(on ? 300 : 100);
}

/* --- flash --------------------------------------------------------------- */

/*
 * The register semantics are not public. Every sequence below is a
 * transcription of the vendor driver's. Do not "simplify" one on the strength
 * of what a bit looks like it does.
 */

static const struct lt6911_regval lt6911_flash_erase_seq[] = {
	{ 0xff, 0x80 }, { LT6911_SYS_ENABLE, 0x01 },
	{ 0x5e, 0xdf }, { 0x58, 0x00 }, { 0x59, 0x51 }, { 0x5a, 0x10 },
	{ 0x5a, 0x00 }, { 0x58, 0x21 },
	{ 0xff, 0x80 }, { LT6911_SYS_ENABLE, 0x01 },
	{ 0x5a, 0x80 }, { 0x5a, 0x84 }, { 0x5a, 0x80 }, { 0x5b, 0x01 },
	{ 0x5c, 0x80 }, { 0x5d, 0x00 }, { 0x5a, 0x81 }, { 0x5a, 0x80 },
};

/* Prologue before programming pages. */
static const struct lt6911_regval lt6911_flash_prog_seq[] = {
	{ 0xff, 0x80 }, { LT6911_SYS_ENABLE, 0x01 },
	{ 0x5a, 0x84 }, { 0x5a, 0x80 }, { 0x5a, 0x84 }, { 0x5a, 0x80 },
};

/* Prologue before reading pages. */
static const struct lt6911_regval lt6911_flash_read_seq[] = {
	{ 0xff, 0x80 }, { LT6911_SYS_ENABLE, 0x01 },
	{ 0x5a, 0x84 }, { 0x5a, 0x80 },
};

/*
 * Handshake through bank 0x81 register 0x08, run after the erase and again
 * after the last programmed page. The register must read back 0xee; the
 * 0xae/0xee pair that follows is a toggle whose purpose is undocumented.
 */
static int lt6911_flash_ack(struct lt6911 *lt)
{
	u8 val;
	int ret;

	ret = lt6911_read(lt, LT6911_BANK_SYS3, LT6911_SYS3_FLASH_ACK, &val);
	if (ret)
		return ret;

	if (val != 0xee)
		return -EIO;

	return lt6911_write(lt, LT6911_BANK_SYS3, LT6911_SYS3_FLASH_ACK, 0xae) ?:
	       lt6911_write(lt, LT6911_BANK_SYS3, LT6911_SYS3_FLASH_ACK, 0xee);
}

/* Program one page. @last marks the final page of the whole transaction. */
static int lt6911_flash_write_page(struct lt6911 *lt, unsigned int offset,
				   const u8 *data, bool last)
{
	const struct lt6911_regval before[] = {
		{ 0x5e, 0xdf }, { 0x5a, 0x20 }, { 0x5a, 0x00 }, { 0x58, 0x21 },
	};
	const struct lt6911_regval after[] = {
		{ 0x5b, 0x01 }, { 0x5c, 0x80 + (offset >> 8) },
		{ 0x5d, offset & 0xff },
		{ 0x5e, 0xc0 }, { 0x5a, 0x90 }, { 0x5a, 0x80 },
		{ 0x5a, last ? 0x88 : 0x84 }, { 0x5a, 0x80 },
	};

	return lt6911_write_sys_seq(lt, before, ARRAY_SIZE(before)) ?:
	       lt6911_write_block(lt, LT6911_BANK_SYS, 0x59, data,
				  LT6911_FLASH_PAGE) ?:
	       lt6911_write_sys_seq(lt, after, ARRAY_SIZE(after));
}

static int lt6911_flash_read_page(struct lt6911 *lt, unsigned int offset,
				  u8 *data)
{
	const struct lt6911_regval before[] = {
		{ 0x5e, 0x5f }, { 0x5a, 0xa0 }, { 0x5a, 0x80 }, { 0x5b, 0x01 },
		{ 0x5c, 0x80 + (offset >> 8) }, { 0x5d, offset & 0xff },
		{ 0x5a, 0x90 }, { 0x5a, 0x80 }, { 0x58, 0x21 },
	};

	return lt6911_write_sys_seq(lt, before, ARRAY_SIZE(before)) ?:
	       lt6911_read_block(lt, LT6911_BANK_SYS, 0x5f, data,
				 LT6911_FLASH_PAGE);
}

static int lt6911_flash_read(struct lt6911 *lt, struct lt6911_flash *flash)
{
	unsigned int i;
	int ret;

	ret = lt6911_write_sys_seq(lt, lt6911_flash_read_seq,
				   ARRAY_SIZE(lt6911_flash_read_seq));
	for (i = 0; !ret && i < sizeof(*flash); i += LT6911_FLASH_PAGE)
		ret = lt6911_flash_read_page(lt, i, (u8 *)flash + i);
	return ret;
}

static int lt6911_flash_write(struct lt6911 *lt,
			      const struct lt6911_flash *flash)
{
	unsigned int i;
	int ret;

	ret = lt6911_write_sys_seq(lt, lt6911_flash_erase_seq,
				   ARRAY_SIZE(lt6911_flash_erase_seq));
	if (ret)
		return ret;
	msleep(500);

	ret = lt6911_flash_ack(lt) ?:
	      lt6911_write_sys_seq(lt, lt6911_flash_prog_seq,
				   ARRAY_SIZE(lt6911_flash_prog_seq));
	for (i = 0; !ret && i < sizeof(*flash); i += LT6911_FLASH_PAGE)
		ret = lt6911_flash_write_page(lt, i, (const u8 *)flash + i,
					      i == LT6911_EDID_SIZE);
	return ret ?: lt6911_flash_ack(lt);
}

/*
 * Write, read back and compare, three times at most. Only a bridge that hangs
 * needs its power cut for that, and it may then start without an EDID, so the
 * second try does without.
 */
static int lt6911_flash_store(struct lt6911 *lt,
			      const struct lt6911_flash *flash)
{
	struct lt6911_flash now;
	int ret, tries;

	for (tries = 0; tries < 3; tries++) {
		if (tries == 2) {
			lt6911_rail(lt, false);
			lt6911_rail(lt, true);
			lt6911_enable(lt);
		}
		ret = lt6911_flash_write(lt, flash) ?:
		      lt6911_flash_read(lt, &now);
		if (!ret && !memcmp(&now, flash, sizeof(now)))
			return 0;
	}

	return ret ?: -EIO;
}

static bool lt6911_edid_valid(const u8 *edid)
{
	static const u8 header[] = { 0x00, 0xff, 0xff, 0xff,
				     0xff, 0xff, 0xff, 0x00 };
	unsigned int i;
	u8 sum[2] = { };

	for (i = 0; i < LT6911_EDID_SIZE; i++)
		sum[i / 128] += edid[i];

	return !memcmp(edid, header, sizeof(header)) && !sum[0] && !sum[1];
}

/* The vendor's repair tool looks for the same marks. */
static bool lt6911_version_valid(const u8 *version)
{
	return strnstr((const char *)version, "(ATX-", LT6911_VERSION_SIZE) ||
	       strnstr((const char *)version, "(Desk-", LT6911_VERSION_SIZE);
}

static bool lt6911_flash_known(struct lt6911 *lt)
{
	return lt6911_edid_valid(lt->flash.edid) ||
	       lt6911_version_valid(lt->flash.version);
}

/*
 * I2C has no checksum, and a version string that is misread here would be
 * written back by the next EDID change. So read until two reads agree. Other
 * LT6911 chips have their EDID elsewhere, and what is here must not be erased.
 *
 * -ENODATA if there is neither an EDID nor a version string: the flash is
 * blank, or the bridge is not ready to show it.
 */
static int lt6911_flash_load(struct lt6911 *lt)
{
	struct lt6911_flash last, now;
	int ret, tries;

	ret = lt6911_check_chip_id(lt) ?: lt6911_flash_read(lt, &now);
	for (tries = 4; !ret && tries; tries--) {
		last = now;
		ret = lt6911_flash_read(lt, &now);
		if (!ret && !memcmp(&now, &last, sizeof(now))) {
			lt->flash = now;
			lt->flash_live = true;
			return lt6911_flash_known(lt) ? 0 : -ENODATA;
		}
	}

	return ret ?: -EIO;
}

/* A bridge that was not ready at the start gets another chance here. */
static void lt6911_flash_load_late(struct lt6911 *lt)
{
	if (lt6911_flash_known(lt) || !lt->power_on)
		return;

	lt6911_flash_load(lt);
	lt6911_disable(lt);
}

/* Before an erase, only a flash that looks blank for a second is blank. */
static int lt6911_flash_load_sure(struct lt6911 *lt)
{
	int ret;

	if (lt6911_flash_known(lt))
		return 0;

	ret = lt6911_flash_load(lt);
	if (ret == -ENODATA) {
		msleep(1000);
		ret = lt6911_flash_load(lt);
	}

	return ret == -ENODATA ? 0 : ret;
}

static int lt6911_flash_replace(struct lt6911 *lt,
				const struct lt6911_flash *new)
{
	struct device *dev = &lt->client->dev;
	struct lt6911_flash now;
	int ret;

	/* A chip that does not answer is not erased. */
	ret = lt6911_flash_read(lt, &now);
	if (ret)
		return ret;

	if (memcmp(&now, new, sizeof(now))) {
		ret = lt6911_flash_store(lt, new);
		if (ret) {
			dev_err(dev, "EDID not written (%d), restoring the old one\n",
				ret);
			lt->flash_live = !lt6911_flash_store(lt, &lt->flash);
			if (!lt->flash_live)
				dev_err(dev, "no EDID left, write one again\n");
			return ret;
		}
	}

	lt->flash = *new;
	lt->flash_live = true;
	return 0;
}

/*
 * Change the EDID or the version string; NULL keeps the old one. If that fails
 * for good, lt->flash still has both, and the next write brings them back.
 */
static int lt6911_flash_set(struct lt6911 *lt, const u8 *edid,
			    const u8 *version)
{
	struct lt6911_flash new;
	int ret;

	/* The bridge is needed even while it is switched off. */
	if (!lt->power_on)
		lt6911_rail(lt, true);

	ret = lt6911_enable(lt) ?: lt6911_flash_load_sure(lt);
	if (!ret && version && lt6911_version_valid(lt->flash.version))
		ret = -EPERM;
	if (!ret) {
		new = lt->flash;
		if (edid)
			memcpy(new.edid, edid, sizeof(new.edid));
		if (version)
			memcpy(new.version, version, sizeof(new.version));
		ret = lt6911_flash_replace(lt, &new);
	}

	/* It only takes the EDID out of its flash when it starts. */
	lt6911_rail(lt, false);
	if (lt->power_on)
		lt6911_rail(lt, true);

	return ret;
}

/* --- video mode ---------------------------------------------------------- */

/* Read a big-endian 16-bit value from two consecutive registers. */
static int lt6911_read_be16(struct lt6911 *lt, u8 bank, u8 reg, u16 *val)
{
	u8 hi, lo;
	int ret;

	ret = lt6911_read(lt, bank, reg, &hi) ?:
	      lt6911_read(lt, bank, reg + 1, &lo);
	if (ret)
		return ret;

	*val = (hi << 8) | lo;
	return 0;
}

/*
 * Frame rate is computed, not read. The bridge exposes a pixel-clock counter
 * rather than a frame counter, so: latch H and V totals, kick a measurement,
 * read back half the pixel clock in units of 1 kHz, and divide. The vendor's
 * comment records why it does not use the datasheet's method -- "there was a
 * significant deviation between the manual scheme and the actual frame rate".
 */
static int lt6911_get_fps(struct lt6911 *lt, u16 *fps)
{
	u16 htotal, vtotal;
	unsigned int i;
	u8 val[3];
	u32 clk;
	int ret;

	ret = lt6911_read_be16(lt, LT6911_BANK_CSI_TOTAL, LT6911_TOTAL_HTOTAL,
			       &htotal) ?:
	      lt6911_read_be16(lt, LT6911_BANK_CSI_TOTAL, LT6911_TOTAL_VTOTAL,
			       &vtotal);
	if (ret)
		return ret;

	msleep(20);

	ret = lt6911_write(lt, LT6911_BANK_CSI, LT6911_CSI_MEASURE,
			   LT6911_CSI_MEASURE_START);
	if (ret)
		return ret;

	/* The vendor's msleep(10); a short sleep wants a bounded one. */
	usleep_range(10000, 15000);

	for (i = 0; i < ARRAY_SIZE(val); i++) {
		ret = lt6911_read(lt, LT6911_BANK_CSI,
				  LT6911_CSI_HALF_PCLK + i, &val[i]);
		if (ret)
			return ret;
	}

	/* Top nibble of the first byte is not part of the count. */
	clk = ((val[0] & 0x0f) << 16) | (val[1] << 8) | val[2];

	/* A bridge that has not locked reports zero totals. */
	if (!htotal || !vtotal)
		return -ENODATA;

	/*
	 * clk is 20 bits and each total is 16, so the products cannot
	 * overflow u32.
	 */
	*fps = DIV_ROUND_CLOSEST(clk * 2000U, (u32)htotal * vtotal);
	return *fps ? 0 : -ENODATA;
}

/* 0 with an empty mode if there is no signal, -ENODATA if it is not settled */
static int lt6911_get_mode(struct lt6911 *lt, struct lt6911_mode *mode)
{
	u16 width, height;
	u8 signal;
	int ret;

	ret = lt6911_write(lt, LT6911_BANK_HDMI, LT6911_HDMI_ENABLE, 0x00) ?:
	      lt6911_read(lt, LT6911_BANK_HDMI, LT6911_HDMI_SIGNAL, &signal);
	if (ret)
		return ret;
	if (signal == LT6911_HDMI_SIGNAL_GONE)
		return 0;
	if (signal != LT6911_HDMI_SIGNAL_STABLE)
		return -ENODATA;

	if (force_width && force_height) {
		*mode = (struct lt6911_mode){ force_width, force_height,
					      force_fps };
		return 0;
	}

	ret = lt6911_read_be16(lt, LT6911_BANK_CSI, LT6911_CSI_VACTIVE,
			       &height) ?:
	      lt6911_read_be16(lt, LT6911_BANK_CSI, LT6911_CSI_HACTIVE,
			       &width);
	if (ret)
		return ret;
	if (!width || !height)
		return -ENODATA;

	/* Without the rate, the size is still good enough for a picture. */
	mode->width = width;
	mode->height = height;
	return lt6911_get_fps(lt, &mode->fps);
}

static void lt6911_publish(struct lt6911 *lt, struct lt6911_mode mode,
			   const char *status)
{
	mutex_lock(&lt->mode_lock);
	lt->mode = mode;
	lt->status = status;
	mutex_unlock(&lt->mode_lock);
}

/*
 * The bridge reports a signal change with one short pulse. It can be over
 * before anything here runs, so the edge counts, not the level.
 */
static irqreturn_t lt6911_irq(int irq, void *data)
{
	return IRQ_WAKE_THREAD;
}

/*
 * One line per change, but not the thousands that a bad cable can make. After
 * too many, look again later, so that the last line is right in the end.
 */
static void lt6911_log(struct lt6911 *lt)
{
	static DEFINE_RATELIMIT_STATE(limit, 600 * HZ, 30);
	char text[sizeof(lt->logged)];

	mutex_lock(&lt->mode_lock);
	if (lt->mode.width)
		scnprintf(text, sizeof(text), "%ux%u at %u Hz", lt->mode.width,
			  lt->mode.height, lt->mode.fps);
	else
		strscpy(text, strcmp(lt->status, "unknown") ? "none" :
							      "unknown");

	if (!strcmp(text, lt->logged)) {
		/* nothing new */
	} else if (__ratelimit(&limit)) {
		strscpy(lt->logged, text);
		dev_info(&lt->client->dev, "input: %s\n", text);
	} else {
		schedule_delayed_work(&lt->log_again, 600 * HZ);
	}
	mutex_unlock(&lt->mode_lock);
}

static void lt6911_log_again(struct work_struct *work)
{
	lt6911_log(container_of(to_delayed_work(work), struct lt6911,
				log_again));
}

/* A pulse that comes during this makes it run again afterwards. */
static irqreturn_t lt6911_thread(int irq, void *data)
{
	struct lt6911 *lt = data;
	struct lt6911_mode mode;
	int ret, tries;

	/* One pulse per change, so nothing else would repeat a failed read. */
	for (tries = 6; tries; tries--) {
		mode = (struct lt6911_mode){ };
		ret = 0;

		mutex_lock(&lt->chip_lock);
		/* Switching the bridge off gives a pulse, too. */
		if (lt->power_on) {
			ret = lt6911_enable(lt) ?: lt6911_get_mode(lt, &mode);
			lt6911_disable(lt);
		}

		/* If the chip does not answer, the old mode may still hold. */
		if (!ret || ret == -ENODATA || tries == 1)
			lt6911_publish(lt, mode,
				       mode.width ? "new res" :
				       ret ? "unknown" : "disappear");
		mutex_unlock(&lt->chip_lock);

		if (!ret)
			break;
		msleep(1000);
	}
	lt6911_log(lt);

	return IRQ_HANDLED;
}

/* --- /proc/lt6911_info ---------------------------------------------------- */

static ssize_t lt6911_status_write(struct file *file, const char __user *ubuf,
				   size_t count, loff_t *ppos)
{
	struct lt6911 *lt = pde_data(file_inode(file));
	char buf[2];

	if (count < sizeof(buf))
		return -EINVAL;
	if (copy_from_user(buf, ubuf, sizeof(buf)))
		return -EFAULT;
	if (memcmp(buf, "ok", sizeof(buf)))
		return -EINVAL;

	mutex_lock(&lt->mode_lock);
	if (!strcmp(lt->status, "new res"))
		lt->status = "stable";
	mutex_unlock(&lt->mode_lock);

	return count;
}

static ssize_t lt6911_power_write(struct file *file, const char __user *ubuf,
				  size_t count, loff_t *ppos)
{
	struct lt6911 *lt = pde_data(file_inode(file));
	bool on;
	int ret;

	ret = kstrtobool_from_user(ubuf, count, &on);
	if (ret)
		return ret;

	mutex_lock(&lt->chip_lock);
	lt->power_on = on;
	if (!on)
		lt6911_publish(lt, (struct lt6911_mode){ }, "disappear");
	lt6911_rail(lt, on);
	mutex_unlock(&lt->chip_lock);

	return count;
}

static ssize_t lt6911_hdmi_power_write(struct file *file,
				       const char __user *ubuf, size_t count,
				       loff_t *ppos)
{
	struct lt6911 *lt = pde_data(file_inode(file));
	bool on;
	int ret;

	ret = kstrtobool_from_user(ubuf, count, &on);
	if (ret)
		return ret;

	/* The splitter is on the same I2C bus. */
	mutex_lock(&lt->chip_lock);
	lt->splitter_on = on;
	gpiod_set_value_cansleep(lt->splitter, on);
	mutex_unlock(&lt->chip_lock);

	return count;
}

static ssize_t lt6911_loopout_power_write(struct file *file,
					  const char __user *ubuf,
					  size_t count, loff_t *ppos)
{
	struct lt6911 *lt = pde_data(file_inode(file));
	unsigned int i;
	bool on;
	int ret;

	ret = kstrtobool_from_user(ubuf, count, &on);
	if (ret)
		return ret;

	mutex_lock(&lt->chip_lock);
	lt->loopout_on = on;
	for (i = 0; i < lt->loopout->ndescs; i++)
		gpiod_set_value_cansleep(lt->loopout->desc[i], on);
	mutex_unlock(&lt->chip_lock);

	return count;
}

static ssize_t lt6911_edid_read(struct file *file, char __user *ubuf,
				size_t count, loff_t *ppos)
{
	struct lt6911 *lt = pde_data(file_inode(file));
	ssize_t ret;

	mutex_lock(&lt->chip_lock);
	lt6911_flash_load_late(lt);
	ret = simple_read_from_buffer(ubuf, count, ppos, lt->flash.edid,
				      lt->flash_live ? LT6911_EDID_SIZE : 0);
	mutex_unlock(&lt->chip_lock);

	return ret;
}

static ssize_t lt6911_edid_write(struct file *file, const char __user *ubuf,
				 size_t count, loff_t *ppos)
{
	struct lt6911 *lt = pde_data(file_inode(file));
	u8 edid[LT6911_EDID_SIZE];
	int ret;

	if (count != sizeof(edid))
		return -EINVAL;
	if (copy_from_user(edid, ubuf, sizeof(edid)))
		return -EFAULT;
	if (!lt6911_edid_valid(edid))
		return -EINVAL;

	mutex_lock(&lt->chip_lock);
	ret = lt6911_flash_set(lt, edid, NULL);
	mutex_unlock(&lt->chip_lock);

	return ret ?: count;
}

/* The string can only be given back to a board that has lost it. */
static ssize_t lt6911_version_write(struct file *file, const char __user *ubuf,
				    size_t count, loff_t *ppos)
{
	struct lt6911 *lt = pde_data(file_inode(file));
	u8 version[LT6911_VERSION_SIZE];
	int ret;

	if (!count || count > sizeof(version))
		return -EINVAL;
	memset(version, 0xff, sizeof(version));
	if (copy_from_user(version, ubuf, count))
		return -EFAULT;

	mutex_lock(&lt->chip_lock);
	if (lt6911_version_valid(lt->flash.version))
		ret = -EPERM;
	else
		ret = lt6911_flash_set(lt, NULL, version);
	mutex_unlock(&lt->chip_lock);

	return ret ?: count;
}

static int lt6911_version_show(struct seq_file *m, void *unused)
{
	struct lt6911 *lt = m->private;
	int len = 0;

	mutex_lock(&lt->chip_lock);
	lt6911_flash_load_late(lt);
	while (len < LT6911_VERSION_SIZE && lt->flash.version[len] &&
	       lt->flash.version[len] != 0xff)
		len++;
	if (len)
		seq_write(m, lt->flash.version, len);
	else
		seq_puts(m, "unknown\n");
	mutex_unlock(&lt->chip_lock);

	return 0;
}

static int lt6911_status_show(struct seq_file *m, void *unused)
{
	struct lt6911 *lt = m->private;

	mutex_lock(&lt->mode_lock);
	seq_printf(m, "%s\n", lt->status);
	mutex_unlock(&lt->mode_lock);

	return 0;
}

#define LT6911_SHOW(__name, __fmt, __value)				\
static int lt6911_##__name##_show(struct seq_file *m, void *unused)	\
{									\
	struct lt6911 *lt = m->private;					\
									\
	seq_printf(m, __fmt "\n", __value);				\
	return 0;							\
}

#define LT6911_TEXT_OPS(__name, __write)				\
static int lt6911_##__name##_open(struct inode *inode, struct file *file) \
{									\
	return single_open(file, lt6911_##__name##_show,		\
			   pde_data(inode));				\
}									\
									\
static const struct proc_ops lt6911_##__name##_ops = {			\
	.proc_open = lt6911_##__name##_open,				\
	.proc_read = seq_read,						\
	.proc_write = __write,						\
	.proc_lseek = seq_lseek,					\
	.proc_release = single_release,					\
}

LT6911_SHOW(width, "%u", READ_ONCE(lt->mode.width))
LT6911_SHOW(height, "%u", READ_ONCE(lt->mode.height))
LT6911_SHOW(fps, "%u", READ_ONCE(lt->mode.fps))
LT6911_SHOW(power, "%s", str_on_off(READ_ONCE(lt->power_on)))
LT6911_SHOW(hdmi_power, "%s", str_on_off(READ_ONCE(lt->splitter_on)))
LT6911_SHOW(loopout_power, "%s", str_on_off(READ_ONCE(lt->loopout_on)))
LT6911_SHOW(hdmi_rx_status, "%s",
	    gpiod_get_value_cansleep(lt->rx_detect) > 0 ? "access" : "extract")
LT6911_SHOW(hdmi_tx_status, "%s",
	    gpiod_get_value_cansleep(lt->tx_detect) > 0 ? "access" : "extract")

LT6911_TEXT_OPS(status, lt6911_status_write);
LT6911_TEXT_OPS(width, NULL);
LT6911_TEXT_OPS(height, NULL);
LT6911_TEXT_OPS(fps, NULL);
LT6911_TEXT_OPS(power, lt6911_power_write);
LT6911_TEXT_OPS(hdmi_power, lt6911_hdmi_power_write);
LT6911_TEXT_OPS(loopout_power, lt6911_loopout_power_write);
LT6911_TEXT_OPS(hdmi_rx_status, NULL);
LT6911_TEXT_OPS(hdmi_tx_status, NULL);
LT6911_TEXT_OPS(version, lt6911_version_write);

static const struct proc_ops lt6911_edid_ops = {
	.proc_read = lt6911_edid_read,
	.proc_write = lt6911_edid_write,
	.proc_lseek = default_llseek,
};

static const struct proc_ops lt6911_edid_snapshot_ops = {
	.proc_read = lt6911_edid_read,
	.proc_lseek = default_llseek,
};

static const struct {
	const char *name;
	umode_t mode;
	const struct proc_ops *ops;
} lt6911_files[] = {
	{ "status",		0644, &lt6911_status_ops },
	{ "width",		0444, &lt6911_width_ops },
	{ "height",		0444, &lt6911_height_ops },
	{ "fps",		0444, &lt6911_fps_ops },
	{ "power",		0644, &lt6911_power_ops },
	{ "hdmi_power",		0644, &lt6911_hdmi_power_ops },
	{ "loopout_power",	0644, &lt6911_loopout_power_ops },
	{ "hdmi_rx_status",	0444, &lt6911_hdmi_rx_status_ops },
	{ "hdmi_tx_status",	0444, &lt6911_hdmi_tx_status_ops },
	{ "edid",		0644, &lt6911_edid_ops },
	{ "edid_snapshot",	0444, &lt6911_edid_snapshot_ops },
	{ "version",		0644, &lt6911_version_ops },
};

/* --- probe --------------------------------------------------------------- */

static int lt6911_probe(struct i2c_client *client)
{
	struct device *dev = &client->dev;
	struct gpio_desc *interrupt;
	struct proc_dir_entry *dir;
	struct lt6911 *lt;
	unsigned int i;
	int ret, tries;

	lt = devm_kzalloc(dev, sizeof(*lt), GFP_KERNEL);
	if (!lt)
		return -ENOMEM;

	i2c_set_clientdata(client, lt);
	lt->client = client;
	lt->status = "disappear";
	ret = devm_mutex_init(dev, &lt->chip_lock) ?:
	      devm_mutex_init(dev, &lt->mode_lock);
	if (ret)
		return ret;
	INIT_DELAYED_WORK(&lt->log_again, lt6911_log_again);

	interrupt = devm_gpiod_get(dev, "interrupt", GPIOD_IN);
	if (IS_ERR(interrupt))
		return dev_err_probe(dev, PTR_ERR(interrupt),
				     "no interrupt GPIO\n");

	lt->splitter = devm_gpiod_get(dev, "hdmi-power", GPIOD_OUT_HIGH);
	if (IS_ERR(lt->splitter))
		return dev_err_probe(dev, PTR_ERR(lt->splitter),
				     "no hdmi-power GPIO\n");
	lt->splitter_on = true;

	lt->power = devm_gpiod_get(dev, "power", GPIOD_OUT_HIGH);
	if (IS_ERR(lt->power))
		return dev_err_probe(dev, PTR_ERR(lt->power),
				     "no power GPIO\n");
	lt->power_on = true;

	/* The output to the monitor. */
	lt->loopout = devm_gpiod_get_array(dev, "loopout", GPIOD_OUT_HIGH);
	if (IS_ERR(lt->loopout))
		return dev_err_probe(dev, PTR_ERR(lt->loopout),
				     "no loopout GPIOs\n");
	lt->loopout_on = true;

	lt->rx_detect = devm_gpiod_get(dev, "hdmi-rx-detect", GPIOD_IN);
	if (IS_ERR(lt->rx_detect))
		return dev_err_probe(dev, PTR_ERR(lt->rx_detect),
				     "no hdmi-rx-detect GPIO\n");

	lt->tx_detect = devm_gpiod_get(dev, "hdmi-tx-detect", GPIOD_IN);
	if (IS_ERR(lt->tx_detect))
		return dev_err_probe(dev, PTR_ERR(lt->tx_detect),
				     "no hdmi-tx-detect GPIO\n");

	/*
	 * Go on even if the bridge does not answer: the splitter also feeds
	 * the monitor and has to stay powered.
	 */
	mutex_lock(&lt->chip_lock);
	lt6911_rail(lt, true);
	for (tries = 5; tries; tries--) {
		ret = lt6911_flash_load(lt);
		if (!ret)
			break;
		msleep(100);
	}
	mutex_unlock(&lt->chip_lock);
	if (ret)
		dev_err(dev, "cannot read the EDID and the version string: %d\n",
			ret);

	ret = devm_request_threaded_irq(dev, gpiod_to_irq(interrupt),
					lt6911_irq, lt6911_thread,
					IRQF_TRIGGER_FALLING, "lt6911", lt);
	if (ret)
		return dev_err_probe(dev, ret, "cannot request IRQ\n");

	/*
	 * Power-cycle the bridge to finish. This is not tidying: it is what
	 * makes the bridge assert its interrupt for whatever is already
	 * plugged in. The vendor's changelog calls it "0.0.11 - fix no HDMI
	 * input issue when insmod".
	 *
	 * The vendor does the same to the splitter. The bridge does not need
	 * that, and the monitor would go dark on every start.
	 */
	mutex_lock(&lt->chip_lock);
	lt6911_rail(lt, false);
	lt6911_rail(lt, true);
	mutex_unlock(&lt->chip_lock);

	dir = proc_mkdir("lt6911_info", NULL);
	if (!dir)
		return -ENOMEM;
	for (i = 0; i < ARRAY_SIZE(lt6911_files); i++) {
		if (!proc_create_data(lt6911_files[i].name,
				      lt6911_files[i].mode, dir,
				      lt6911_files[i].ops, lt)) {
			proc_remove(dir);
			return -ENOMEM;
		}
	}

	dev_info(dev, "ready\n");

	return 0;
}

/* A restart of the board must not cut a flash write short. */
static void lt6911_shutdown(struct i2c_client *client)
{
	struct lt6911 *lt = i2c_get_clientdata(client);

	mutex_lock(&lt->chip_lock);
}

static const struct of_device_id lt6911_of_match[] = {
	{ .compatible = "lontium,lt6911uxc" },
	{ }
};

/* Built in, and there is no way to unbind it, so there is no remove(). */
static struct i2c_driver lt6911_driver = {
	.probe = lt6911_probe,
	.shutdown = lt6911_shutdown,
	.driver = {
		.name = "lt6911-manage",
		.of_match_table = lt6911_of_match,
		.suppress_bind_attrs = true,
		/* Other drivers can start during the waits for the bridge. */
		.probe_type = PROBE_PREFER_ASYNCHRONOUS,
	},
};
builtin_i2c_driver(lt6911_driver);
