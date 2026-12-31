/* The two functions cityman-android-photo-patch puts into Waydroid's
 * libgbm_mesa_wrapper.so. For reading and for another build of the library:
 * nothing here is compiled for the package.
 *
 * gbm_import(gbm, fd, width, height, stride, modifier, format) and
 * gbm_map(bo, width, height, &addr, &map_data) of minigbm's
 * gbm_mesa_wrapper.cpp, with one thing added: width > 4096 and height == 1
 * becomes 4096 by (width + 4095) / 4096, as gbm_mesa_bo_create() makes it.
 *
 * clang -c, then ld.lld --section-start=.imp=IMP --section-start=.map=MAP
 *   --defsym=fmt=FMT --defsym=plt_import=PI --defsym=plt_map=PM
 *            IMP     MAP     FMT                   PI      PM
 *   32 bit   0x3b98  0x3c2c  0x3561 (thumb)        0x4ea0  0x4eb0
 *   64 bit   0x3e20  0x4078  0x3084                0x5740  0x5750
 * FMT is get_gbm_mesa_format(), PI and PM the PLT entries of gbm_bo_import()
 * and gbm_bo_map(). */
#ifdef __aarch64__
	.section .imp,"ax",%progbits
imp:	sub	sp, sp, #0x80
	stp	x29, x30, [sp, #0x50]
	stp	x19, x20, [sp, #0x60]
	str	x21, [sp, #0x70]
	add	x29, sp, #0x50
	cmp	w3, #1
	b.ne	1f
	cmp	w2, #4096
	b.ls	1f
	mov	w8, #4095
	add	w3, w2, w8
	lsr	w3, w3, #12
	mov	w2, #4096
1:	mov	x19, x0
	stp	xzr, xzr, [sp]
	stp	xzr, xzr, [sp, #0x10]
	stp	xzr, xzr, [sp, #0x20]
	stp	xzr, xzr, [sp, #0x30]
	stp	w2, w3, [sp]
	str	w1, [sp, #0x10]
	str	w4, [sp, #0x20]
	str	x5, [sp, #0x40]
	mov	w0, w6
	bl	fmt
	mov	w1, #1
	stp	w0, w1, [sp, #8]
	mov	x0, x19
	mov	w1, #0x5504
	mov	x2, sp
	mov	w3, wzr
	bl	plt_import
	ldr	x21, [sp, #0x70]
	ldp	x19, x20, [sp, #0x60]
	ldp	x29, x30, [sp, #0x50]
	add	sp, sp, #0x80
	ret
	.section .map,"ax",%progbits
map:	sub	sp, sp, #0x30
	stp	x29, x30, [sp, #0x10]
	str	x19, [sp, #0x20]
	add	x29, sp, #0x10
	mov	x19, x3
	mov	x7, x4
	mov	w3, w1
	mov	w4, w2
	cmp	w4, #1
	b.ne	1f
	cmp	w3, #4096
	b.ls	1f
	mov	w8, #4095
	add	w4, w3, w8
	lsr	w4, w4, #12
	mov	w3, #4096
1:	mov	w1, wzr
	mov	w2, wzr
	mov	w5, #3
	str	wzr, [sp]
	mov	x6, sp
	bl	plt_map
	cmp	x0, #0
	csinv	x0, x0, xzr, ne
	str	x0, [x19]
	ldr	x19, [sp, #0x20]
	ldp	x29, x30, [sp, #0x10]
	add	sp, sp, #0x30
	ret
#else
	.syntax unified
	.thumb
	.section .imp,"ax",%progbits
	.thumb_func
imp:	push	{r4-r7,lr}
	sub	sp, #0x4c
	mov	r4, r0
	mov	r5, r1
	mov	r6, r2
	mov	r7, r3
	cmp	r7, #1
	bne	1f
	cmp.w	r6, #4096
	bls	1f
	addw	r7, r6, #4095
	lsrs	r7, r7, #12
	mov.w	r6, #4096
1:	ldr	r0, [sp, #0x70]
	bl	fmt
	mov	r1, sp
	movs	r2, #0
	movs	r3, #0x44
2:	str	r2, [r1, r3]
	subs	r3, #4
	bpl	2b
	strd	r6, r7, [sp]
	movs	r2, #1
	strd	r0, r2, [sp, #8]
	str	r5, [sp, #0x10]
	ldr	r2, [sp, #0x60]
	str	r2, [sp, #0x20]
	ldrd	r2, r3, [sp, #0x68]
	strd	r2, r3, [sp, #0x40]
	mov	r0, r4
	mov	r2, sp
	movw	r1, #0x5504
	movs	r3, #0
	blx	plt_import
	add	sp, #0x4c
	pop	{r4-r7,pc}
	.section .map,"ax",%progbits
	.thumb_func
map:	push	{r4,lr}
	sub	sp, #0x18
	mov	r4, r3
	mov	r3, r1
	cmp	r2, #1
	bne	1f
	cmp.w	r3, #4096
	bls	1f
	addw	r2, r3, #4095
	lsrs	r2, r2, #12
	mov.w	r3, #4096
1:	movs	r1, #3
	strd	r2, r1, [sp]
	add	r1, sp, #0x10
	ldr	r2, [sp, #0x20]
	strd	r1, r2, [sp, #8]
	movs	r1, #0
	movs	r2, #0
	str	r1, [sp, #0x10]
	blx	plt_map
	cbnz	r0, 2f
	mov.w	r0, #-1
2:	str	r0, [r4]
	add	sp, #0x18
	pop	{r4,pc}
#endif
