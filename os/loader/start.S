@ Entry from boot0 or FEL: secure SVC with the MMU and caches off. With KERNEL
@ defined this is the FEL stub that starts Linux straight from RAM, otherwise it
@ runs the flash loader.
	.arch armv7-a
	.arch_extension sec
	.global _start
_start:
	cpsid	aif, #0x13
	mrc	p15, 0, r0, c1, c0, 0
	tst	r0, #4			@ clean the D-cache only if it is in use
	beq	1f
	bl	flush
1:	mrc	p15, 0, r0, c1, c0, 0
	bic	r0, r0, #0x1000		@ I
	bic	r0, r0, #0x2000		@ V, use VBAR
	bic	r0, r0, #0x5		@ C, M
	mcr	p15, 0, r0, c1, c0, 0
	isb
	mov	r0, #0
	mcr	p15, 0, r0, c7, c5, 0	@ I-cache
	mcr	p15, 0, r0, c8, c7, 0	@ TLB
	dsb
	isb
	mrc	p15, 0, r0, c1, c0, 1	@ ACTLR.SMP, needed for coherent caches
	orr	r0, r0, #0x40
	mcr	p15, 0, r0, c1, c0, 1
	ldr	r0, =24000000		@ CNTFRQ
	mcr	p15, 0, r0, c14, c0, 0
	mrc	p15, 0, r0, c1, c1, 2	@ NSACR, allow VFP and NEON
	orr	r0, r0, #0xc00
	mcr	p15, 0, r0, c1, c1, 2
	isb

	ldr	sp, =0x40f00000

	@ CPU to 1008 MHz, as on the stock system. The core voltage is fixed.
	ldr	r4, =0x03001000
	ldr	r5, =0x00000302		@ run from the 24 MHz oscillator
	str	r5, [r4, #0x500]
	ldr	r5, [r4]
	bic	r5, r5, #0x20000000	@ lock detection off while changing N
	str	r5, [r4]
	bic	r5, r5, #0xff00
	orr	r5, r5, #0x2900
	str	r5, [r4]
	orr	r5, r5, #0x20000000
	str	r5, [r4]
3:	ldr	r5, [r4]
	tst	r5, #0x10000000
	beq	3b
	mov	r5, #0x400		@ settle, 40 us at 24 MHz
4:	subs	r5, r5, #1
	bne	4b
	ldr	r5, =0x03000302		@ PLL, AXI / 3, APB / 4
	str	r5, [r4, #0x500]
	dsb
#ifdef KERNEL	/* FEL boot: come back to FEL if the watchdog fires */
	ldr	r4, =0x07000108
	ldr	r5, =0x5aa5a55a
	str	r5, [r4]
	ldr	r4, =0x030090a0		@ 16 s, whole system reset
	mov	r5, #1
	str	r5, [r4, #0x14]
	mov	r5, #0xb1
	str	r5, [r4, #0x18]
	ldr	r5, =0x14af
	str	r5, [r4, #0x10]
	ldr	r0, =KERNEL
	ldr	r1, =DTB
#else
	mrc	p15, 0, r0, c1, c0, 0
	orr	r0, r0, #0x1800		@ I-cache and branch prediction
	mcr	p15, 0, r0, c1, c0, 0
	isb
	ldr	r0, =__bss_start
	ldr	r1, =__bss_end
	mov	r2, #0
2:	cmp	r0, r1
	strlo	r2, [r0], #4
	blo	2b
	b	loader
#endif

	.global start_linux
start_linux:
	mov	r3, r0
	mov	r2, r1
	mrc	p15, 0, r0, c1, c0, 0
	bic	r0, r0, #0x1000
	mcr	p15, 0, r0, c1, c0, 0
	mov	r0, #0
	mcr	p15, 0, r0, c7, c5, 0
	mvn	r1, #0
	dsb
	isb
	bx	r3

flush:	@ clean and invalidate the data cache by set and way
	mrc	p15, 1, r0, c0, c0, 1
	ands	r3, r0, #0x7000000
	mov	r3, r3, lsr #23
	beq	5f
	mov	r10, #0
1:	add	r2, r10, r10, lsr #1
	mov	r1, r0, lsr r2
	and	r1, r1, #7
	cmp	r1, #2
	blt	4f
	mcr	p15, 2, r10, c0, c0, 0
	isb
	mrc	p15, 1, r1, c0, c0, 0
	and	r2, r1, #7
	add	r2, r2, #4
	ldr	r4, =0x3ff
	ands	r4, r4, r1, lsr #3
	clz	r5, r4
	ldr	r7, =0x7fff
	ands	r7, r7, r1, lsr #13
2:	mov	r9, r4
3:	orr	r11, r10, r9, lsl r5
	orr	r11, r11, r7, lsl r2
	mcr	p15, 0, r11, c7, c14, 2
	subs	r9, r9, #1
	bge	3b
	subs	r7, r7, #1
	bge	2b
4:	add	r10, r10, #2
	cmp	r3, r10
	bgt	1b
5:	mov	r10, #0
	mcr	p15, 2, r10, c0, c0, 0
	dsb
	isb
	bx	lr
	.ltorg
