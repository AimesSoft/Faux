.text
.p2align 4
.globl _lab_tuned
_lab_tuned:
stp x19,x20,[sp,#-32]!
str x21,[sp,#16]
mov x21,sp
mov x7,x1
ldp x8,x9,[x3]
ldr x10,[x3,#16]
ldp x19,x20,[x3,#32]
adrp x6,L_tuned_table@PAGE
add x6,x6,L_tuned_table@PAGEOFF
L_tuned_dispatch:
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_0:
ldr w17,[x1]
mov x11,x20
ubfx w16,w17,#24,#8
ldr x12,[x0,x16]
cmp w11,w12
cset x11,lt
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_1:
ldr w17,[x1]
ubfx w14,w17,#8,#8
ldr x11,[x0,x14]
ubfx w15,w17,#16,#8
ldr x12,[x2,x15]
ubfx w16,w17,#24,#8
ldr x13,[x2,x16]
cmp x11,#0
csel x12,x12,x13,ne
add x1,x7,x12
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_2:
ldr w17,[x1]
mov x11,x19
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
smull x11,w11,w12
cmp x11,w11,sxtw
b.ne L_tuned_err1
mov x19,x11
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_3:
ldr w17,[x1]
mov x11,x19
ubfx w16,w17,#24,#8
ldr x12,[x0,x16]
adds w11,w11,w12
b.vs L_tuned_err1
sxtw x11,w11
mov x19,x11
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_4:
ldr w17,[x1]
mov x11,x19
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
sdiv w13,w11,w12
msub w11,w13,w12,w11
sxtw x11,w11
mov x19,x11
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_5:
ldr w17,[x1]
mov x11,x19
lsl x11,x11,#32
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_6:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
asr x12,x11,#63
add x11,x11,x12,lsr #62
asr x11,x11,#2
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_7:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
ubfx w16,w17,#24,#8
ldr x12,[x0,x16]
adds x11,x11,x12
b.vs L_tuned_err1
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_8:
ldr w17,[x1]
mov x11,x20
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
and x13,x12,#255
ldr x13,[x0,x13]
adds w11,w11,w13
b.vs L_tuned_err1
sxtw x11,w11
mov x20,x11
cmp x8,#0
b.eq L_tuned_err5
sub x8,x8,#1
ubfx w15,w17,#16,#8
ldr x13,[x0,x15]
cmp w11,w13
cset x13,lt
ubfx x14,x12,#8,#8
str x13,[x0,x14]
lsr x12,x12,#16
add x12,x7,x12
add x1,x1,#4
csel x1,x12,x1,lt
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_9:
mov w11,#0
b L_tuned_done
L_tuned_10:
ldr w17,[x1]
cmp x8,#0
b.eq L_tuned_err2
sub x8,x8,#1
ubfx w14,w17,#8,#8
ldr x11,[x2,x14]
add x10,x10,#1
add x12,x1,#4
str x12,[sp,#-16]!
add x1,x7,x11
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_11:
ldr x1,[sp],#16
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_12:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x2,x15]
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_13:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
ubfx w16,w17,#24,#8
ldr x12,[x0,x16]
cmp w11,w12
cset x11,lt
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_14:
ldr x11,[x0,#8]
ldr x12,[x0,#16]
ldr x13,[x0,#56]
L_tuned_super_loop_14:
ldr x14,[x4,#0]
ldr x15,[x4,#8]
adds w14,w14,w15
b.vs L_tuned_super_14_5_1
sxtw x14,w14
movz x19,#8899
movk x19,#33255,lsl #16
mul x19,x14,x19
asr x19,x19,#41
sub w19,w19,w14,asr #31
mov w20,#1009
msub w14,w19,w20,w14
sxtw x14,w14
str x14,[x4,#0]
adds w15,w14,w11
b.vs L_tuned_super_14_11_1
sxtw x15,w15
movz x19,#8899
movk x19,#33255,lsl #16
mul x19,x15,x19
asr x19,x19,#41
sub w19,w19,w15,asr #31
mov w20,#1009
msub w15,w19,w20,w15
sxtw x15,w15
str x15,[x4,#8]
adds w11,w11,w13
b.vs L_tuned_super_14_14_1
sxtw x11,w11
cmp x8,#0
b.eq L_tuned_super_14_14_2
sub x8,x8,#1
cmp w11,w12
b.lt L_tuned_super_loop_14
str xzr,[x0,#0]
mov x19,#0
str x19,[x0,#24]
mov x19,#1
str x19,[x0,#32]
str x11,[x0,#8]
str x14,[x0,#40]
str x15,[x0,#48]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_15:
ldr x11,[x0,#8]
ldr x12,[x0,#40]
ldr x13,[x0,#16]
ldr x14,[x0,#48]
L_tuned_super_loop_15:
cmp x11,x5
b.hs L_tuned_super_15_0_4
adds w15,w11,w12
b.vs L_tuned_super_15_1_1
sxtw x15,w15
str x15,[x4,x11,lsl #3]
mov x19,x11
adds w11,w11,w14
b.vs L_tuned_super_15_3_1
sxtw x11,w11
cmp x8,#0
b.eq L_tuned_super_15_3_2
sub x8,x8,#1
cmp w11,w13
b.lt L_tuned_super_loop_15
str x19,[x0,#24]
str xzr,[x0,#0]
str x11,[x0,#8]
str x15,[x0,#32]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_16:
ldr x11,[x0,#8]
ldr x12,[x0,#56]
ldr x13,[x0,#80]
ldr x14,[x0,#16]
ldr x15,[x0,#48]
L_tuned_super_loop_16:
cmp x11,x5
b.hs L_tuned_super_16_0_4
ldr x16,[x4,x11,lsl #3]
mov w19,#3
smull x16,w16,w19
cmp x16,w16,sxtw
b.ne L_tuned_super_16_3_1
adds w16,w16,w12
b.vs L_tuned_super_16_4_1
sxtw x16,w16
movz x19,#8899
movk x19,#33255,lsl #16
mul x19,x16,x19
asr x19,x19,#41
sub w19,w19,w16,asr #31
mov w20,#1009
msub w16,w19,w20,w16
sxtw x16,w16
str x16,[x4,x11,lsl #3]
adds w13,w13,w16
b.vs L_tuned_super_16_9_1
sxtw x13,w13
mov x19,x11
adds w11,w11,w15
b.vs L_tuned_super_16_10_1
sxtw x11,w11
cmp x8,#0
b.eq L_tuned_super_16_10_2
sub x8,x8,#1
cmp w11,w14
b.lt L_tuned_super_loop_16
str x19,[x0,#24]
str x19,[x0,#72]
str xzr,[x0,#0]
str x11,[x0,#8]
str x16,[x0,#32]
str x13,[x0,#80]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_17:
ldr w17,[x1]
ubfx w14,w17,#8,#8
ldr x11,[x0,x14]
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
and x13,x12,#255
ldr x13,[x0,x13]
adds w11,w11,w13
b.vs L_tuned_err1
sxtw x11,w11
ubfx w14,w17,#8,#8
str x11,[x0,x14]
cmp x8,#0
b.eq L_tuned_err5
sub x8,x8,#1
ubfx w15,w17,#16,#8
ldr x13,[x0,x15]
cmp w11,w13
cset x13,lt
ubfx x14,x12,#8,#8
str x13,[x0,x14]
lsr x12,x12,#16
add x12,x7,x12
add x1,x1,#4
csel x1,x12,x1,lt
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_18:
ldr w17,[x1]
cmp x8,#0
b.eq L_tuned_err2
sub x8,x8,#1
cmp x9,#0
b.eq L_tuned_err3
sub x9,x9,#1
ubfx w14,w17,#8,#8
ldr x11,[x2,x14]
add x12,x1,#4
str x12,[sp,#-16]!
add x1,x7,x11
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_tuned_err1:
mov w11,#1
b L_tuned_done
L_tuned_err2:
mov w11,#2
b L_tuned_done
L_tuned_err3:
mov w11,#3
b L_tuned_done
L_tuned_err4:
mov w11,#4
b L_tuned_done
L_tuned_err5:
mov w11,#5
b L_tuned_done
L_tuned_super_14_5_1:
mov w11,#57
b L_tuned_done
L_tuned_super_14_11_1:
mov w11,#105
b L_tuned_done
L_tuned_super_14_14_1:
mov w11,#129
b L_tuned_done
L_tuned_super_14_14_2:
mov w11,#130
b L_tuned_done
L_tuned_super_15_0_4:
mov w11,#20
b L_tuned_done
L_tuned_super_15_1_1:
mov w11,#25
b L_tuned_done
L_tuned_super_15_3_1:
mov w11,#41
b L_tuned_done
L_tuned_super_15_3_2:
mov w11,#42
b L_tuned_done
L_tuned_super_16_0_4:
mov w11,#20
b L_tuned_done
L_tuned_super_16_3_1:
mov w11,#41
b L_tuned_done
L_tuned_super_16_4_1:
mov w11,#49
b L_tuned_done
L_tuned_super_16_9_1:
mov w11,#89
b L_tuned_done
L_tuned_super_16_10_1:
mov w11,#97
b L_tuned_done
L_tuned_super_16_10_2:
mov w11,#98
b L_tuned_done
L_tuned_done:
stp x8,x9,[x3]
str x10,[x3,#16]
sub x1,x1,x7
str x1,[x3,#24]
stp x19,x20,[x3,#32]
mov w0,w11
mov sp,x21
ldr x21,[sp,#16]
ldp x19,x20,[sp],#32
ret
.section __DATA_CONST,__const
.p2align 3
L_tuned_table:
.quad L_tuned_0
.quad L_tuned_1
.quad L_tuned_2
.quad L_tuned_3
.quad L_tuned_4
.quad L_tuned_5
.quad L_tuned_6
.quad L_tuned_7
.quad L_tuned_8
.quad L_tuned_9
.quad L_tuned_10
.quad L_tuned_11
.quad L_tuned_12
.quad L_tuned_13
.quad L_tuned_14
.quad L_tuned_15
.quad L_tuned_16
.quad L_tuned_17
.quad L_tuned_18
