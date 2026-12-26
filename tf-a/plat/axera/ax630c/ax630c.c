/*
 * Copyright (c) 2026, Axera AX630C platform contributors. All rights reserved.
 *
 * SPDX-License-Identifier: BSD-3-Clause
 *
 * Taken from open-nanokvm-pro. Changed for open-nanokvm-atx, December 2026.
 */

#include <string.h>

#include <arch_helpers.h>
#include <common/bl_common.h>
#include <drivers/arm/gicv2.h>
#include <drivers/console.h>
#include <drivers/delay_timer.h>
#include <drivers/generic_delay_timer.h>
#include <drivers/ti/uart/uart_16550.h>
#include <lib/mmio.h>
#include <lib/psci/psci.h>
#include <lib/xlat_tables/xlat_tables_compat.h>
#include <plat/common/platform.h>

#include <platform_def.h>

#define GIC_BASE		UL(0x01850000)
#define GIC_SIZE		UL(0x8000)

#define SYS_BASE		UL(0x02340000)
#define SYS_SIZE		UL(0x1000)
#define RESET_CONTROL		(SYS_BASE + UL(0xa8))
#define RESET_CHIP		U(1)
/*
 * The second core waits in the boot ROM. After every event, it jumps to the
 * address in this pair of registers unless it is zero.
 */
#define CPU1_ENTRY_LOW		(SYS_BASE + UL(0xdc))
#define CPU1_ENTRY_HIGH		(SYS_BASE + UL(0xe0))

/* WDT0, its clock mux, and UART0 */
#define PERIPH_BASE		UL(0x04840000)
#define PERIPH_SIZE		UL(0x41000)
#define WDT_ENABLE		(PERIPH_BASE + UL(0x00))
#define WDT_RELOAD		(PERIPH_BASE + UL(0x0c))
#define WDT_LOAD		(PERIPH_BASE + UL(0x18))
#define WDT_COUNT		(PERIPH_BASE + UL(0x24))
#define WDT_KICK		(PERIPH_BASE + UL(0x30))
#define WDT_KICK_MAGIC		U(0x61696370)
#define CLK_MUX			(PERIPH_BASE + UL(0x30000))
#define CLK_MUX_SET		(PERIPH_BASE + UL(0x300a8))
#define CLK_MUX_WDT0_24MHZ	(U(1) << 19)
#define UART0_BASE		(PERIPH_BASE + UL(0x40000))

/* The program that starts the kernel, see loader.S */
extern const uint8_t loader_start[], loader_end[];

static entry_point_info_t bl33 = {
	.h = {
		.type = PARAM_EP,
		.version = VERSION_1,
		.size = (uint16_t)sizeof(entry_point_info_t),
		.attr = NON_SECURE,
	},
	.pc = BL33_BASE,
	.spsr = SPSR_64(MODE_EL1, MODE_SP_ELX, DISABLE_ALL_EXCEPTIONS),
};

static uintptr_t warm_boot_entry;

/* A register in another clock domain, which takes a level and not a pulse */
static void strobe(uintptr_t address, uint32_t value)
{
	mmio_write_32(address, value);
	udelay(1U);
	mmio_write_32(address, 0U);
}

/*
 * The first-stage loader has set up the clocks, DRAM and the UART, and always
 * loads the same images, so its arguments are not needed.
 */
void bl31_early_platform_setup2(u_register_t arg0, u_register_t arg1,
				u_register_t arg2, u_register_t arg3)
{
	static console_t console;

	(void)console_16550_register(UART0_BASE, 0U, 0U, &console);
	generic_delay_timer_init();

	/*
	 * The loader logs how the watchdog was found at power-on. This tells if
	 * it already runs while the first-stage loader reads the images.
	 */
	bl33.args.arg0 = mmio_read_32(WDT_ENABLE);
	bl33.args.arg1 = mmio_read_32(WDT_RELOAD);
	bl33.args.arg2 = mmio_read_32(WDT_COUNT);
	bl33.args.arg3 = mmio_read_32(CLK_MUX);

	/*
	 * If anything hangs before the kernel takes over the watchdog, the
	 * first-stage loader starts the other slot. The chip is reset when the
	 * counter has run down twice. It counts in units of 2^16 clocks.
	 */
	mmio_write_32(CLK_MUX_SET, CLK_MUX_WDT0_24MHZ);
	mmio_write_32(WDT_RELOAD, (30U * SYS_COUNTER_FREQ) >> 16);
	strobe(WDT_LOAD, 1U);
	strobe(WDT_KICK, WDT_KICK_MAGIC);
	mmio_write_32(WDT_ENABLE, 1U);
}

void bl31_plat_arch_setup(void)
{
	const mmap_region_t regions[] = {
		MAP_REGION_FLAT(BL31_BASE, BL31_END - BL31_BASE,
				MT_MEMORY | MT_RW | MT_SECURE),
		MAP_REGION_FLAT(BL_CODE_BASE, BL_CODE_END - BL_CODE_BASE,
				MT_CODE | MT_SECURE),
		MAP_REGION_FLAT(BL_RO_DATA_BASE, BL_RO_DATA_END - BL_RO_DATA_BASE,
				MT_RO_DATA | MT_SECURE),
		MAP_REGION_FLAT(GIC_BASE, GIC_SIZE,
				MT_DEVICE | MT_RW | MT_SECURE),
		MAP_REGION_FLAT(SYS_BASE, SYS_SIZE,
				MT_DEVICE | MT_RW | MT_SECURE),
		MAP_REGION_FLAT(PERIPH_BASE, PERIPH_SIZE,
				MT_DEVICE | MT_RW | MT_SECURE),
		MAP_REGION_FLAT(LOADER_BLOCK, LOADER_BLOCK_SIZE,
				MT_MEMORY | MT_RW | MT_NS),
		{0}
	};

	mmap_add(regions);
	init_xlat_tables();
	enable_mmu_el3(0U);
}

void bl31_platform_setup(void)
{
	static const gicv2_driver_data_t gic = {
		.gicd_base = GIC_BASE + UL(0x1000),
		.gicc_base = GIC_BASE + UL(0x2000),
	};

	gicv2_driver_init(&gic);
	gicv2_distif_init();
	gicv2_pcpu_distif_init();
	gicv2_cpuif_enable();

	/* The loader starts with the caches off, so it must reach the DRAM. */
	(void)memcpy((void *)BL33_BASE, loader_start,
		     (size_t)(loader_end - loader_start));
	flush_dcache_range(BL33_BASE, (size_t)(loader_end - loader_start));
}

struct entry_point_info *bl31_plat_get_next_image_ep_info(uint32_t type)
{
	return (type == NON_SECURE) ? &bl33 : NULL;
}

unsigned int plat_get_syscnt_freq2(void)
{
	return SYS_COUNTER_FREQ;
}

const unsigned char *plat_get_power_domain_tree_desc(void)
{
	static const unsigned char tree[] = { 1U, PLATFORM_CORE_COUNT };

	return tree;
}

int plat_core_pos_by_mpidr(u_register_t mpidr)
{
	mpidr &= MPIDR_AFFINITY_MASK;

	return (mpidr < PLATFORM_CORE_COUNT) ? (int)mpidr : -1;
}

/* The first core is never off, so this is always about the second. */
static int cpu_on(u_register_t mpidr)
{
	mmio_write_32(CPU1_ENTRY_HIGH, 0U);
	mmio_write_32(CPU1_ENTRY_LOW, (uint32_t)warm_boot_entry);
	dsbsy();
	sev();

	return PSCI_E_SUCCESS;
}

static void cpu_on_finish(const psci_power_state_t *state)
{
	gicv2_pcpu_distif_init();
	gicv2_cpuif_enable();
}

static void __dead2 system_reset(void)
{
	/* The other bits let the watchdogs reset the chip. */
	mmio_setbits_32(RESET_CONTROL, RESET_CHIP);

	while (true) {
		wfi();
	}
}

int plat_setup_psci_ops(uintptr_t entry, const plat_psci_ops_t **ops)
{
	static const plat_psci_ops_t psci_ops = {
		.pwr_domain_on = cpu_on,
		.pwr_domain_on_finish = cpu_on_finish,
		.system_reset = system_reset,
	};

	warm_boot_entry = entry;
	*ops = &psci_ops;

	return 0;
}
