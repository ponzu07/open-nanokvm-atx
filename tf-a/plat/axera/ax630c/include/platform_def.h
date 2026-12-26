/*
 * Copyright (c) 2026, Axera AX630C platform contributors. All rights reserved.
 *
 * SPDX-License-Identifier: BSD-3-Clause
 *
 * Changed for open-nanokvm-atx, December 2026.
 */

#ifndef PLATFORM_DEF_H
#define PLATFORM_DEF_H

#include <arch.h>
#include <lib/utils_def.h>
#include <plat/common/common_def.h>

#define PLATFORM_LINKER_FORMAT		"elf64-littleaarch64"
#define PLATFORM_LINKER_ARCH		aarch64
#define PLATFORM_STACK_SIZE		UL(0x800)
#define SYS_COUNTER_FREQ		U(24000000)

/* One cluster of two Cortex-A53s */
#define PLATFORM_CORE_COUNT		U(2)
#define PLAT_MAX_PWR_LVL		MPIDR_AFFLVL1
#define PLAT_MAX_RET_STATE		U(1)
#define PLAT_MAX_OFF_STATE		U(2)

/* The first-stage loader puts BL31 and BL33 at these fixed addresses. */
#define BL31_BASE			UL(0x40040000)
#define BL31_LIMIT			UL(0x40080000)
#define BL33_BASE			UL(0x5c000400)
/* Mapped as one block to write BL33 */
#define LOADER_BLOCK			UL(0x5c000000)
#define LOADER_BLOCK_SIZE		UL(0x200000)

#define PLAT_PHY_ADDR_SPACE_SIZE	(ULL(1) << 32)
#define PLAT_VIRT_ADDR_SPACE_SIZE	(ULL(1) << 32)
#define MAX_XLAT_TABLES			U(6)
#define MAX_MMAP_REGIONS		U(8)

#define CACHE_WRITEBACK_GRANULE		(U(1) << 6)

#endif /* PLATFORM_DEF_H */
