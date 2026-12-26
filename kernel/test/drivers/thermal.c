// SPDX-License-Identifier: GPL-2.0
/*
 * axera_thermal.cを丸ごと取り込み、温度センサーの模型を相手に、カーネルも実機も使わずに試す。
 */
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

/* --- 模型 ------------------------------------------------------------------ */

#define REFERENCE	497	/* 公開のドライバーが、読めないときに使う値 */

static struct {
	uint32_t regs[0x80], fuse;
	uint32_t step, reference;
	long now_ms, wrong_until;	/* wrong_untilまで、wrongを返す */
	uint32_t wrong;
	bool torn;	/* 次に読む値は、書き換わる途中のもの */
	bool reset;	/* 上限を超えたと見て、SoCをリセットした */
} m;

static uint32_t step_at(int temp)
{
	return (temp + 277.65) * REFERENCE * 242 / 90000;
}

static uint32_t readl(const void *address)
{
	if (m.torn) {
		m.torn = false;
		return 0x155;
	}
	switch ((const char *)address - (const char *)m.regs) {
	case 0x78: return m.now_ms < m.wrong_until ? m.wrong : m.step;
	case 0xb0: return m.reference;
	}
	return *(const uint32_t *)address;
}

/* 最初のローダーが、リセットを許したまま渡してくる。上限は0から始まる。 */
static void writel(uint32_t value, void *address)
{
	uint32_t *limits = &m.regs[0xd0 / 4];

	*(uint32_t *)address = value;
	if (m.regs[0xc8 / 4] && (m.step >= limits[0] || m.step >= limits[1] ||
				 m.step >= limits[2]))
		m.reset = true;
}

/* --- カーネルの代わり ------------------------------------------------------ */

typedef uint32_t u32;
#define __iomem
#define BIT(n)			(1U << (n))
#define GENMASK(high, low)	((2U << (high)) - (1U << (low)))
#define div_u64(a, b)		((a) / (b))
#define IS_ERR(p)		(!(p))
#define PTR_ERR(p)		(-ENODEV)
#define PTR_ERR_OR_ZERO(p)	((p) ? 0 : -ENODEV)
#define dev_err_probe(dev, err, ...)	((void)(dev), (err))
#define fsleep(us)		((void)(us))
#define msleep(ms)		(m.now_ms += (ms))
#define readl_poll_timeout(address, value, done, pause, limit)		\
	((value) = readl(address), (done) ? 0 : -ETIMEDOUT)

struct device { int unused; };
struct platform_device { struct device dev; };
struct clk_bulk_data;
struct reset_control;
struct of_device_id { const char *compatible; };
struct platform_driver {
	int (*probe)(struct platform_device *pdev);
	struct {
		const char *name;
		const struct of_device_id *of_match_table;
		bool suppress_bind_attrs;
	} driver;
};
#define builtin_platform_driver(drv)	static struct platform_driver *driver = &drv
#define devm_platform_ioremap_resource(pdev, n)	((n) ? (void *)&m.fuse : m.regs)
#define devm_clk_bulk_get_all_enabled(dev, clocks)	(*(clocks) = NULL, 1)
#define devm_reset_control_array_get_exclusive(dev)	((struct reset_control *)&m)
#define reset_control_deassert(resets)	((resets) ? 0 : -EINVAL)

struct thermal_zone_device { void *priv; };
struct thermal_zone_device_ops {
	int (*get_temp)(struct thermal_zone_device *zone, int *temp);
};
static struct thermal_zone_device zone;
static const struct thermal_zone_device_ops *ops;
#define thermal_zone_device_priv(zone)	((zone)->priv)
#define devm_thermal_of_zone_register(dev, id, data, operations)	\
	(zone.priv = (data), ops = (operations), &zone)

#include "axera_thermal.c"

/* --- 試すこと -------------------------------------------------------------- */

static void check(bool ok, const char *what)
{
	if (!ok) {
		printf("NG %s\n", what);
		exit(1);
	}
}

static int start(uint32_t step, uint32_t reference)
{
	static struct platform_device pdev;

	m = (typeof(m)){ .step = step, .reference = reference };
	return driver->probe(&pdev);
}

static bool reads(int temp)
{
	int now;

	return !ops->get_temp(&zone, &now) && abs(now - temp * 1000) < 1000;
}

int main(void)
{
	static const uint32_t nonsense[] = { 0, 1, 0x100, 0x3fe, 0x3ff };
	unsigned int i;
	int now;

	check(!start(step_at(65), REFERENCE) && !m.reset, "65度で起動できない");
	for (i = 0; i < 3; i++)
		check(m.regs[0xd0 / 4 + i] - step_at(119) <= 2, "リセットする温度");
	for (now = -20; now < 100; now += 5) {
		m.step = step_at(now);
		check(reads(now) && !m.now_ms, "温度の計算");
	}
	m.torn = true;
	check(reads(95), "書き換わる途中の値を信じた");

	/* 読み違いが1秒続く。本当の熱さは、続くので伝わる。 */
	m.step = step_at(65);
	m.wrong = step_at(115);
	m.wrong_until = 1000;
	check(reads(65), "1度の読み違いを信じた");
	m.step = step_at(112);
	check(reads(112), "本当に熱いのに伝えない");

	/* ありえない値は、温度として伝えない。 */
	for (i = 0; i < sizeof(nonsense) / sizeof(nonsense[0]); i++) {
		m.step = nonsense[i];
		check(ops->get_temp(&zone, &now), "ありえない値を信じた");
	}
	m.step = step_at(65);
	m.reference = 0;
	check(ops->get_temp(&zone, &now), "基準がないのに信じた");

	/* 起動のときに壊れていれば使わず、SoCもリセットさせない。 */
	check(start(0, REFERENCE) && !m.reset && start(step_at(65), 0) && !m.reset &&
	      start(step_at(130), REFERENCE) && !m.reset, "壊れたセンサーを使った");
	puts("ok 温度は、1度の読み違いでは再起動せず、熱さが続けば伝わる");
	return 0;
}
