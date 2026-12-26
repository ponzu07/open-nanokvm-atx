// SPDX-License-Identifier: GPL-2.0-only
/*
 * Temperature sensor of the Axera AX630C (AX620E family).
 *
 * The registers and the formula are those of Axera's driver for Linux 4.19
 * (GPL v2, https://github.com/sipeed/maix_ax620e_sdk_kernel) and of its port
 * in https://github.com/onekvm/linux-6.18-ax620e (GPL-2.0-only).
 */

#include <linux/bits.h>
#include <linux/clk.h>
#include <linux/delay.h>
#include <linux/io.h>
#include <linux/iopoll.h>
#include <linux/math64.h>
#include <linux/mod_devicetable.h>
#include <linux/platform_device.h>
#include <linux/reset.h>
#include <linux/thermal.h>

/* Registers without a comment are written with what the vendor writes. */
#define AXERA_THM_ENABLE	0x00
#define AXERA_THM_MA_CTRL	0x0c
#define AXERA_THM_CTRL		0x18
#define AXERA_THM_CLK_EN	0x1c
#define AXERA_THM_RSTN		0x24
#define AXERA_THM_ONE_SHOT	0x38	/* measure these channels once */
#define AXERA_THM_TEMP		0x78	/* result of channel 0 */
#define AXERA_THM_VREF		0xb0	/* result of channel 14 */
#define AXERA_THM_MON_CH	0xc4	/* measure these channels all the time */
#define AXERA_THM_MON_EN	0xc8
#define AXERA_THM_MON_INTERVAL	0xcc
#define AXERA_THM_HIGH		0xd0
#define AXERA_THM_MEDIAN	0xd4
#define AXERA_THM_LOW		0xd8
#define AXERA_THM_INT_MASK	0x104

#define AXERA_THM_CH_TEMP	BIT(0)
#define AXERA_THM_CH_VREF	BIT(14)
#define AXERA_THM_RESULT	GENMASK(9, 0)

/* The vendor's highest limit, in millidegrees */
#define AXERA_THM_RESET_TEMP	120000
/* Anything below the critical trip of the device tree */
#define AXERA_THM_HOT		100000

/* A register that changes while it is read can give any value. */
static u32 axera_thermal_result(void __iomem *reg)
{
	u32 last, now = readl(reg);

	do {
		last = now;
		now = readl(reg);
	} while (now != last);

	return now & AXERA_THM_RESULT;
}

static int axera_thermal_read(void __iomem *regs, int *temp)
{
	u32 step = axera_thermal_result(regs + AXERA_THM_TEMP);
	u32 vref = axera_thermal_result(regs + AXERA_THM_VREF);

	if (!vref)
		return -EIO;

	*temp = (int)div_u64(90000000ULL * step, vref * 242) - 277650;
	if (*temp < -40000 || *temp > 150000)
		return -ERANGE;

	return 0;
}

static int axera_thermal_get_temp(struct thermal_zone_device *zone, int *temp)
{
	void __iomem *regs = thermal_zone_device_priv(zone);
	int ret;

	ret = axera_thermal_read(regs, temp);
	/* Heat lasts. One wrong reading must not restart the board. */
	if (!ret && *temp >= AXERA_THM_HOT) {
		msleep(2000);
		ret = axera_thermal_read(regs, temp);
	}

	return ret;
}

static const struct thermal_zone_device_ops axera_thermal_ops = {
	.get_temp = axera_thermal_get_temp,
};

/* Which of the three resets the chip is not public. The interrupt is unused. */
static void axera_thermal_set_limits(void __iomem *regs, u32 step)
{
	writel(step, regs + AXERA_THM_LOW);
	writel(step, regs + AXERA_THM_MEDIAN);
	writel(step, regs + AXERA_THM_HIGH);
}

static int axera_thermal_start(struct device *dev, void __iomem *regs, u32 trim)
{
	u32 step, vref, limit;
	int ret;

	writel(0, regs + AXERA_THM_RSTN);
	writel(0, regs + AXERA_THM_MON_EN);
	writel(BIT(1) | BIT(0), regs + AXERA_THM_CLK_EN);
	writel(0x100, regs + AXERA_THM_MON_INTERVAL);
	writel(AXERA_THM_CH_TEMP | AXERA_THM_CH_VREF, regs + AXERA_THM_MON_CH);
	writel(0, regs + AXERA_THM_INT_MASK);
	writel(1, regs + AXERA_THM_MA_CTRL);
	writel(1, regs + AXERA_THM_ENABLE);
	writel(trim << 5 | 0x18, regs + AXERA_THM_CTRL);
	writel(1, regs + AXERA_THM_RSTN);
	writel(AXERA_THM_CH_VREF, regs + AXERA_THM_ONE_SHOT);
	fsleep(100);

	/*
	 * The first-stage loader has allowed the sensor to reset the chip, and
	 * the limits start at 0. So begin with the highest ones, and set the
	 * real ones only if the chip is below them: it could never boot again
	 * with a sensor that reads wrong.
	 */
	axera_thermal_set_limits(regs, AXERA_THM_RESULT);
	if (readl(regs + AXERA_THM_HIGH) != AXERA_THM_RESULT)
		return dev_err_probe(dev, -EIO, "limits cannot be set\n");
	writel(1, regs + AXERA_THM_MON_EN);

	ret = readl_poll_timeout(regs + AXERA_THM_TEMP, step,
				 step & AXERA_THM_RESULT, 100, 10000);
	if (ret)
		return dev_err_probe(dev, ret, "no reading\n");

	step = axera_thermal_result(regs + AXERA_THM_TEMP);
	vref = axera_thermal_result(regs + AXERA_THM_VREF);
	limit = div_u64((AXERA_THM_RESET_TEMP + 277650ULL) * vref * 242,
			90000000);
	if (step >= limit)
		return dev_err_probe(dev, -ERANGE,
				     "impossible reading: %u, reference %u\n",
				     step, vref);
	axera_thermal_set_limits(regs, limit);

	return 0;
}

static int axera_thermal_probe(struct platform_device *pdev)
{
	struct device *dev = &pdev->dev;
	struct reset_control *resets;
	struct clk_bulk_data *clks;
	void __iomem *regs, *fuse;
	u32 trim;
	int ret;

	regs = devm_platform_ioremap_resource(pdev, 0);
	if (IS_ERR(regs))
		return PTR_ERR(regs);

	/* The first-stage loader copies it here from the fuses. */
	fuse = devm_platform_ioremap_resource(pdev, 1);
	if (IS_ERR(fuse))
		return PTR_ERR(fuse);
	trim = readl(fuse);
	if (!trim || trim > 0x1f)
		trim = 7;	/* the vendor's value for a chip without one */

	ret = devm_clk_bulk_get_all_enabled(dev, &clks);
	if (ret < 0)
		return dev_err_probe(dev, ret, "no clocks\n");

	resets = devm_reset_control_array_get_exclusive(dev);
	if (IS_ERR(resets))
		return dev_err_probe(dev, PTR_ERR(resets), "no resets\n");
	ret = reset_control_deassert(resets);
	if (ret)
		return ret;

	ret = axera_thermal_start(dev, regs, trim);
	if (ret)
		return ret;

	return PTR_ERR_OR_ZERO(devm_thermal_of_zone_register(dev, 0, regs,
							     &axera_thermal_ops));
}

static const struct of_device_id axera_thermal_of_match[] = {
	{ .compatible = "axera,ax630c-tsensor" },
	{ }
};

static struct platform_driver axera_thermal_driver = {
	.probe = axera_thermal_probe,
	.driver = {
		.name = "axera-thermal",
		.of_match_table = axera_thermal_of_match,
		.suppress_bind_attrs = true,
	},
};
builtin_platform_driver(axera_thermal_driver);
