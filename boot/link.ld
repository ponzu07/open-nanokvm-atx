/* SPLは、U-Bootの区画のイメージをこのアドレスに展開し、先頭から実行させる。 */
SECTIONS
{
	. = 0x5c000400;
	.text : { *(.text._start) *(.text .text.*) }
	.data : { *(.rodata .rodata.*) *(.data .data.*) *(.bss .bss.*) }
	/DISCARD/ : { *(.eh_frame*) }
}
