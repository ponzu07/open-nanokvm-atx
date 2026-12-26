#
# Copyright (c) 2026, Axera AX630C platform contributors. All rights reserved.
#
# SPDX-License-Identifier: BSD-3-Clause
#
# Changed for open-nanokvm-atx, December 2026.
#

include drivers/arm/gic/v2/gicv2.mk
include lib/xlat_tables_v2/xlat_tables.mk

PLAT_INCLUDES		:=	-Iplat/axera/ax630c/include

BL31_SOURCES		+=	${GICV2_SOURCES}				\
				${XLAT_TABLES_LIB_SRCS}				\
				drivers/delay_timer/delay_timer.c		\
				drivers/delay_timer/generic_delay_timer.c	\
				drivers/ti/uart/aarch64/16550_console.S		\
				lib/cpus/aarch64/cortex_a53.S			\
				plat/axera/ax630c/ax630c.c			\
				plat/axera/ax630c/ax630c_helpers.S		\
				plat/axera/ax630c/loader.S			\
				plat/common/aarch64/crash_console_helpers.S	\
				plat/common/plat_gicv2.c			\
				plat/common/plat_psci_common.c

# The program from boot/, given as LOADER=path
$(eval $(call add_define_val,LOADER,'"$(LOADER)"'))

# The second core waits in the boot ROM until PSCI releases it.
COLD_BOOT_SINGLE_CPU	:=	1
HW_ASSISTED_COHERENCY	:=	0
USE_COHERENT_MEM	:=	0
ENABLE_SVE_FOR_NS	:=	0
SEPARATE_CODE_AND_RODATA :=	1

# Cortex-A53 r0p4
ERRATA_A53_835769	:=	1
ERRATA_A53_843419	:=	1
ERRATA_A53_855873	:=	1
ERRATA_A53_1530924	:=	1

# BL33 is entered at EL1. Without this, EL2 keeps its reset state and the
# normal world starts as AArch32.
INIT_UNUSED_NS_EL2	:=	1
