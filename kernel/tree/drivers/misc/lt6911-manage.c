// SPDX-License-Identifier: GPL-2.0
// Changed for open-nanokvm-atx, December 2026.
/*
 * Lontium LT6911UXC HDMI-to-CSI-2 bridge on the Sipeed NanoKVM-Pro.
 *
 * The bridge's CSI-2 output belongs to the capture drivers. This one powers the
 * bridge and the LT86102UXE splitter in front of it, and publishes what the
 * source is sending in the device's "mode" attribute: width, height and frame
 * rate, all 0 without a signal.
 *
 * Reduced to that from the open-nanokvm-pro driver, a port of the vendor's 4.19
 * drivers/misc/lt6911_manage.c v0.0.32 (GPL-2.0).
 *
 * Copyright (c) 2026 the open-nanokvm-pro contributors.
 */

#include <linux/delay.h>
#include <linux/devm-helpers.h>
#include <linux/gpio/consumer.h>
#include <linux/i2c.h>
#include <linux/interrupt.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/sysfs.h>
#include <linux/workqueue.h>

/*
 * The LT6911UXC presents one 8-bit register window per bank and switches
 * banks through register 0xff.
 */
#define LT6911_REG_BANK			0xff

#define LT6911_BANK_SYS			0x80
#define LT6911_BANK_SYS3		0x81	/* chip ID */
#define LT6911_BANK_CSI			0x85	/* CSI-side timing info */
#define LT6911_BANK_HDMI		0x86	/* HDMI-side signal info */
#define LT6911_BANK_SYS2		0x90	/* watchdog */
#define LT6911_BANK_CSI_TOTAL		0xd4	/* CSI H/V totals */

/* Bank 0x80. */
#define LT6911_SYS_ENABLE		0xee	/* 1 = registers live */

/* Bank 0x81. */
#define LT6911_SYS3_CHIP_ID		0x00	/* 0x00..0x02 = 17 04 83 */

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

struct lt6911_mode {
	u16 width;
	u16 height;
	u16 fps;
};

struct lt6911 {
	struct i2c_client *client;
	struct delayed_work work;
	unsigned int retries;
	struct mutex lock;	/* protects mode */
	struct lt6911_mode mode;
};

/* --- chip access --------------------------------------------------------- */

static int lt6911_write(struct lt6911 *lt, u8 bank, u8 reg, u8 val)
{
	int ret;

	ret = i2c_smbus_write_byte_data(lt->client, LT6911_REG_BANK, bank);
	if (ret < 0)
		goto err;

	ret = i2c_smbus_write_byte_data(lt->client, reg, val);
	if (ret < 0)
		goto err;

	return 0;
err:
	dev_err(&lt->client->dev, "write %02x:%02x = %02x failed: %d\n", bank,
		reg, val, ret);
	return ret;
}

static int lt6911_read(struct lt6911 *lt, u8 bank, u8 reg, u8 *val)
{
	int ret;

	ret = i2c_smbus_write_byte_data(lt->client, LT6911_REG_BANK, bank);
	if (ret < 0)
		goto err;

	ret = i2c_smbus_read_byte_data(lt->client, reg);
	if (ret < 0)
		goto err;

	*val = ret;
	return 0;
err:
	dev_err(&lt->client->dev, "read %02x:%02x failed: %d\n", bank, reg,
		ret);
	return ret;
}

/* Read a big-endian 16-bit value from two consecutive registers. */
static int lt6911_read_be16(struct lt6911 *lt, u8 bank, u8 reg, u16 *val)
{
	u8 hi, lo;
	int ret;

	ret = lt6911_read(lt, bank, reg, &hi);
	if (ret)
		return ret;
	ret = lt6911_read(lt, bank, reg + 1, &lo);
	if (ret)
		return ret;

	*val = (hi << 8) | lo;
	return 0;
}

static int lt6911_enable(struct lt6911 *lt)
{
	return lt6911_write(lt, LT6911_BANK_SYS, LT6911_SYS_ENABLE, 0x01);
}

static int lt6911_disable(struct lt6911 *lt)
{
	return lt6911_write(lt, LT6911_BANK_SYS, LT6911_SYS_ENABLE, 0x00);
}

/*
 * The bridge has its own watchdog that reloads its firmware if the host stops
 * talking to it. Reading the info registers takes long enough to trip it, so
 * the vendor turns it off before every poll and never turns it back on.
 */
static int lt6911_disable_watchdog(struct lt6911 *lt)
{
	return lt6911_write(lt, LT6911_BANK_SYS2, LT6911_SYS2_WATCHDOG, 0x00);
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
		dev_err(&lt->client->dev,
			"not an LT6911UXC: ID %02x %02x %02x\n", id[0], id[1],
			id[2]);
		return -ENODEV;
	}

	return 0;
}

/* --- video mode ---------------------------------------------------------- */

static int lt6911_get_res(struct lt6911 *lt, u16 *width, u16 *height)
{
	int ret;

	ret = lt6911_read_be16(lt, LT6911_BANK_CSI, LT6911_CSI_VACTIVE,
			       height);
	if (ret)
		return ret;

	return lt6911_read_be16(lt, LT6911_BANK_CSI, LT6911_CSI_HACTIVE,
				width);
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
			       &htotal);
	if (ret)
		return ret;
	ret = lt6911_read_be16(lt, LT6911_BANK_CSI_TOTAL, LT6911_TOTAL_VTOTAL,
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
		return -EAGAIN;

	/*
	 * clk is 20 bits and each total is 16, so the products cannot
	 * overflow u32.
	 */
	*fps = (clk * 2000U) / ((u32)htotal * vtotal);
	return 0;
}

static int lt6911_get_mode(struct lt6911 *lt, struct lt6911_mode *mode)
{
	u8 signal;
	int ret;

	ret = lt6911_write(lt, LT6911_BANK_HDMI, LT6911_HDMI_ENABLE, 0x00);
	if (ret)
		return ret;

	ret = lt6911_read(lt, LT6911_BANK_HDMI, LT6911_HDMI_SIGNAL, &signal);
	if (ret)
		return ret;
	if (signal == LT6911_HDMI_SIGNAL_GONE)
		return 0;
	if (signal != LT6911_HDMI_SIGNAL_STABLE)
		return -EAGAIN;

	ret = lt6911_get_res(lt, &mode->width, &mode->height);
	if (ret)
		return ret;
	if (!mode->width || !mode->height)
		return -EAGAIN;

	return lt6911_get_fps(lt, &mode->fps);
}

static void lt6911_work_fn(struct work_struct *work)
{
	struct lt6911 *lt = container_of(to_delayed_work(work), struct lt6911,
					 work);
	struct lt6911_mode mode = { };
	int ret;

	ret = lt6911_enable(lt);
	if (!ret) {
		ret = lt6911_disable_watchdog(lt) ?: lt6911_get_mode(lt, &mode);
		lt6911_disable(lt);
	}

	mutex_lock(&lt->lock);
	lt->mode = mode;
	mutex_unlock(&lt->lock);

	/* One pulse per change, so nothing else would repeat a failed read. */
	if (ret && lt->retries) {
		lt->retries--;
		schedule_delayed_work(&lt->work, HZ);
	}
}

/*
 * The bridge reports a signal change with one short pulse. It can be over
 * before anything here runs, so the edge counts, not the level.
 */
static irqreturn_t lt6911_irq(int irq, void *data)
{
	struct lt6911 *lt = data;

	lt->retries = 5;
	mod_delayed_work(system_wq, &lt->work, 0);

	return IRQ_HANDLED;
}

static ssize_t mode_show(struct device *dev, struct device_attribute *attr,
			 char *buf)
{
	struct lt6911 *lt = dev_get_drvdata(dev);
	struct lt6911_mode mode;

	mutex_lock(&lt->lock);
	mode = lt->mode;
	mutex_unlock(&lt->lock);

	return sysfs_emit(buf, "%u %u %u\n", mode.width, mode.height, mode.fps);
}
static DEVICE_ATTR_RO(mode);

static struct attribute *lt6911_attrs[] = {
	&dev_attr_mode.attr,
	NULL
};
ATTRIBUTE_GROUPS(lt6911);

/* --- probe --------------------------------------------------------------- */

static int lt6911_probe(struct i2c_client *client)
{
	struct gpio_desc *interrupt, *power, *splitter;
	struct device *dev = &client->dev;
	struct gpio_descs *loopout;
	struct lt6911 *lt;
	int ret, i;

	lt = devm_kzalloc(dev, sizeof(*lt), GFP_KERNEL);
	if (!lt)
		return -ENOMEM;

	lt->client = client;
	i2c_set_clientdata(client, lt);
	ret = devm_mutex_init(dev, &lt->lock);
	if (ret)
		return ret;

	interrupt = devm_gpiod_get(dev, "interrupt", GPIOD_IN);
	if (IS_ERR(interrupt))
		return dev_err_probe(dev, PTR_ERR(interrupt),
				     "no interrupt GPIO\n");

	splitter = devm_gpiod_get(dev, "hdmi-power", GPIOD_OUT_HIGH);
	if (IS_ERR(splitter))
		return dev_err_probe(dev, PTR_ERR(splitter),
				     "no hdmi-power GPIO\n");

	power = devm_gpiod_get(dev, "power", GPIOD_OUT_HIGH);
	if (IS_ERR(power))
		return dev_err_probe(dev, PTR_ERR(power), "no power GPIO\n");

	/* The output to the monitor. */
	loopout = devm_gpiod_get_array(dev, "loopout", GPIOD_OUT_HIGH);
	if (IS_ERR(loopout))
		return dev_err_probe(dev, PTR_ERR(loopout),
				     "no loopout GPIOs\n");

	/*
	 * The bridge takes a moment to answer. Go on even if it does not: the
	 * splitter also feeds the monitor and has to stay powered.
	 */
	for (i = 0; i < 5; i++) {
		msleep(100);
		ret = lt6911_check_chip_id(lt);
		if (!ret)
			break;
	}

	/* In this order, devm frees the interrupt before the work it queues. */
	ret = devm_delayed_work_autocancel(dev, &lt->work, lt6911_work_fn);
	if (ret)
		return ret;
	ret = devm_request_irq(dev, gpiod_to_irq(interrupt), lt6911_irq,
			       IRQF_TRIGGER_FALLING, "lt6911", lt);
	if (ret)
		return dev_err_probe(dev, ret, "cannot request IRQ\n");

	/*
	 * Power-cycle both rails to finish. This is not tidying: it is what
	 * makes the bridge assert its interrupt for whatever is already
	 * plugged in. The vendor's changelog calls it "0.0.11 - fix no HDMI
	 * input issue when insmod".
	 *
	 * The splitter goes off first and comes back last, exactly as the
	 * vendor sequences it.
	 */
	gpiod_set_value_cansleep(splitter, 0);
	gpiod_set_value_cansleep(power, 0);
	msleep(100);
	gpiod_set_value_cansleep(power, 1);
	msleep(100);
	gpiod_set_value_cansleep(splitter, 1);

	dev_info(dev, "ready\n");

	return 0;
}

static const struct of_device_id lt6911_of_match[] = {
	{ .compatible = "lontium,lt6911uxc" },
	{ }
};
MODULE_DEVICE_TABLE(of, lt6911_of_match);

static struct i2c_driver lt6911_driver = {
	.probe = lt6911_probe,
	.driver = {
		.name = "lt6911-manage",
		.of_match_table = lt6911_of_match,
		.dev_groups = lt6911_groups,
	},
};
module_i2c_driver(lt6911_driver);

MODULE_DESCRIPTION("Lontium LT6911UXC bridge on the NanoKVM-Pro");
MODULE_LICENSE("GPL");
