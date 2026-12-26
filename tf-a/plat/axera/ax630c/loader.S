/*
 * Copyright (c) 2026, open-nanokvm-atx contributors. All rights reserved.
 *
 * SPDX-License-Identifier: BSD-3-Clause
 */

/* The program from boot/, which starts the kernel. It takes the place of the
 * U-Boot that the first-stage loader has put at BL33_BASE. */
	.section .rodata.loader, "a"
	.balign	8
	.global	loader_start
	.global	loader_end
loader_start:
	.incbin LOADER
loader_end:
