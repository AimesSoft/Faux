
invariant.o:	file format mach-o arm64

Disassembly of section __TEXT,__text:

0000000000000000 <ltmp0>:
       0: 31000429     	adds	w9, w1, #0x1
       4: 54000067     	b.vc	0x10 <ltmp0+0x10>
       8: 52800080     	mov	w0, #0x4                ; =4
       c: d65f03c0     	ret
      10: aa0003e8     	mov	x8, x0
      14: 52800000     	mov	w0, #0x0                ; =0
      18: b9000d09     	str	w9, [x8, #0xc]
      1c: d65f03c0     	ret

0000000000000020 <_iterate>:
      20: a9bc5ff8     	stp	x24, x23, [sp, #-0x40]!
      24: a90157f6     	stp	x22, x21, [sp, #0x10]
      28: a9024ff4     	stp	x20, x19, [sp, #0x20]
      2c: a9037bfd     	stp	x29, x30, [sp, #0x30]
      30: b9400415     	ldr	w21, [x0, #0x4]
      34: 34000335     	cbz	w21, 0x98 <_iterate+0x78>
      38: aa0003f3     	mov	x19, x0
      3c: b9400016     	ldr	w22, [x0]
      40: b9400c14     	ldr	w20, [x0, #0xc]
      44: 340002f6     	cbz	w22, 0xa0 <_iterate+0x80>
      48: 90000017     	adrp	x23, 0x0 <ltmp0>
      4c: 93407e88     	sxtw	x8, w20
      50: 8b34d108     	add	x8, x8, w20, sxtw #4
      54: eb28c11f     	cmp	x8, w8, sxtw
      58: 54000341     	b.ne	0xc0 <_iterate+0xa0>
      5c: 11000d08     	add	w8, w8, #0x3
      60: 1ad60d09     	sdiv	w9, w8, w22
      64: 1b16a134     	msub	w20, w9, w22, w8
      68: 710006b5     	subs	w21, w21, #0x1
      6c: 540000c1     	b.ne	0x84 <_iterate+0x64>
      70: f94002e8     	ldr	x8, [x23]
      74: aa1303e0     	mov	x0, x19
      78: aa1403e1     	mov	x1, x20
      7c: d63f0100     	blr	x8
      80: 35000260     	cbnz	w0, 0xcc <_iterate+0xac>
      84: b9400a68     	ldr	w8, [x19, #0x8]
      88: 34000208     	cbz	w8, 0xc8 <_iterate+0xa8>
      8c: 51000508     	sub	w8, w8, #0x1
      90: b9000a68     	str	w8, [x19, #0x8]
      94: 35fffdd5     	cbnz	w21, 0x4c <_iterate+0x2c>
      98: 52800000     	mov	w0, #0x0                ; =0
      9c: 1400000c     	b	0xcc <_iterate+0xac>
      a0: 528f0f08     	mov	w8, #0x7878             ; =30840
      a4: 72bf0f08     	movk	w8, #0xf878, lsl #16
      a8: 3204cfe9     	mov	w9, #-0xf0f0f10         ; =-252645136
      ac: 0b080288     	add	w8, w20, w8
      b0: 6b09011f     	cmp	w8, w9
      b4: 52800068     	mov	w8, #0x3                ; =3
      b8: 1a9f8500     	csinc	w0, w8, wzr, hi
      bc: 14000004     	b	0xcc <_iterate+0xac>
      c0: 52800020     	mov	w0, #0x1                ; =1
      c4: 14000002     	b	0xcc <_iterate+0xac>
      c8: 528000a0     	mov	w0, #0x5                ; =5
      cc: a9437bfd     	ldp	x29, x30, [sp, #0x30]
      d0: a9424ff4     	ldp	x20, x19, [sp, #0x20]
      d4: a94157f6     	ldp	x22, x21, [sp, #0x10]
      d8: a8c45ff8     	ldp	x24, x23, [sp], #0x40
      dc: d65f03c0     	ret

00000000000000e0 <_joined>:
      e0: a9bc5ff8     	stp	x24, x23, [sp, #-0x40]!
      e4: a90157f6     	stp	x22, x21, [sp, #0x10]
      e8: a9024ff4     	stp	x20, x19, [sp, #0x20]
      ec: a9037bfd     	stp	x29, x30, [sp, #0x30]
      f0: 52807e35     	mov	w21, #0x3f1             ; =1009
      f4: b9000015     	str	w21, [x0]
      f8: b9400416     	ldr	w22, [x0, #0x4]
      fc: 34000396     	cbz	w22, 0x16c <_joined+0x8c>
     100: aa0003f3     	mov	x19, x0
     104: b9400c14     	ldr	w20, [x0, #0xc]
     108: 52845877     	mov	w23, #0x22c3            ; =8899
     10c: 72b03cf7     	movk	w23, #0x81e7, lsl #16
     110: 90000018     	adrp	x24, 0x0 <ltmp0>
     114: 93407e88     	sxtw	x8, w20
     118: 8b34d108     	add	x8, x8, w20, sxtw #4
     11c: eb28c11f     	cmp	x8, w8, sxtw
     120: 540002a1     	b.ne	0x174 <_joined+0x94>
     124: 11000d08     	add	w8, w8, #0x3
     128: 9b377d09     	smull	x9, w8, w23
     12c: 8b498109     	add	x9, x8, x9, lsr #32
     130: 13097d2a     	asr	w10, w9, #9
     134: 0b497d49     	add	w9, w10, w9, lsr #31
     138: 1b15a134     	msub	w20, w9, w21, w8
     13c: 710006d6     	subs	w22, w22, #0x1
     140: 540000c1     	b.ne	0x158 <_joined+0x78>
     144: f9400308     	ldr	x8, [x24]
     148: aa1303e0     	mov	x0, x19
     14c: aa1403e1     	mov	x1, x20
     150: d63f0100     	blr	x8
     154: 35000160     	cbnz	w0, 0x180 <_joined+0xa0>
     158: b9400a68     	ldr	w8, [x19, #0x8]
     15c: 34000108     	cbz	w8, 0x17c <_joined+0x9c>
     160: 51000508     	sub	w8, w8, #0x1
     164: b9000a68     	str	w8, [x19, #0x8]
     168: 35fffd76     	cbnz	w22, 0x114 <_joined+0x34>
     16c: 52800000     	mov	w0, #0x0                ; =0
     170: 14000004     	b	0x180 <_joined+0xa0>
     174: 52800020     	mov	w0, #0x1                ; =1
     178: 14000002     	b	0x180 <_joined+0xa0>
     17c: 528000a0     	mov	w0, #0x5                ; =5
     180: a9437bfd     	ldp	x29, x30, [sp, #0x30]
     184: a9424ff4     	ldp	x20, x19, [sp, #0x20]
     188: a94157f6     	ldp	x22, x21, [sp, #0x10]
     18c: a8c45ff8     	ldp	x24, x23, [sp], #0x40
     190: d65f03c0     	ret

0000000000000194 <_split>:
     194: 52807e28     	mov	w8, #0x3f1              ; =1009
     198: b9000008     	str	w8, [x0]
     19c: 90000008     	adrp	x8, 0x0 <ltmp0>
     1a0: f9400101     	ldr	x1, [x8]
     1a4: d61f0020     	br	x1
