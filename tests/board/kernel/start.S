// ブートローダーの代わり。デバイスツリーの場所を渡して、カーネルに移る。番地はboard.pyと同じ
	.globl _start
_start:	ldr x0, =0x40001000
	mov x1, xzr
	mov x2, xzr
	mov x3, xzr
	ldr x4, =0x40200000
	br x4
	.ltorg
