.text
.p2align 4
.globl _lab_selected
_lab_selected:
stp x19,x20,[sp,#-32]!
str x21,[sp,#16]
mov x21,sp
mov x7,x1
ldp x8,x9,[x3]
ldr x10,[x3,#16]
ldp x19,x20,[x3,#32]
adrp x6,L_selected_table@PAGE
add x6,x6,L_selected_table@PAGEOFF
L_selected_dispatch:
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_0:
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
L_selected_1:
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
L_selected_2:
ldr w17,[x1]
mov x11,x19
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
smull x11,w11,w12
cmp x11,w11,sxtw
b.ne L_selected_err1
mov x19,x11
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_3:
ldr w17,[x1]
mov x11,x19
ubfx w16,w17,#24,#8
ldr x12,[x0,x16]
adds w11,w11,w12
b.vs L_selected_err1
sxtw x11,w11
mov x19,x11
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_4:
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
L_selected_5:
ldr w17,[x1]
mov x11,x19
lsl x11,x11,#32
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_6:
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
L_selected_7:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
ubfx w16,w17,#24,#8
ldr x12,[x0,x16]
adds x11,x11,x12
b.vs L_selected_err1
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_8:
ldr w17,[x1]
mov x11,x20
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
and x13,x12,#255
ldr x13,[x0,x13]
adds w11,w11,w13
b.vs L_selected_err1
sxtw x11,w11
mov x20,x11
cmp x8,#0
b.eq L_selected_err5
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
L_selected_9:
mov w11,#0
b L_selected_done
L_selected_10:
ldr w17,[x1]
cmp x8,#0
b.eq L_selected_err2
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
L_selected_11:
ldr x1,[sp],#16
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_12:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x2,x15]
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_13:
ldr w17,[x1]
mov x11,x19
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
L_selected_14:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x2,x15]
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_15:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
ldr x11,[x4,x11,lsl #3]
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_16:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
ubfx w16,w17,#24,#8
ldr x12,[x0,x16]
adds w11,w11,w12
b.vs L_selected_err1
sxtw x11,w11
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_17:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
sdiv w13,w11,w12
msub w11,w13,w12,w11
sxtw x11,w11
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_18:
ldr w17,[x1]
ubfx w14,w17,#8,#8
ldr x11,[x0,x14]
ubfx w15,w17,#16,#8
ldr x12,[x0,x15]
str x12,[x4,x11,lsl #3]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_19:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
mov x12,x19
adds w11,w11,w12
b.vs L_selected_err1
sxtw x11,w11
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_20:
ldr w17,[x1]
mov x11,x19
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
and x13,x12,#255
ldr x13,[x0,x13]
adds w11,w11,w13
b.vs L_selected_err1
sxtw x11,w11
mov x19,x11
cmp x8,#0
b.eq L_selected_err5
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
L_selected_21:
ldr w17,[x1]
mov x11,x20
cmp x11,x5
b.hs L_selected_err4
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_22:
ldr w17,[x1]
mov x11,x20
mov x12,x19
adds w11,w11,w12
b.vs L_selected_err1
sxtw x11,w11
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_23:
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
L_selected_24:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x2,x15]
mov x20,x11
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_25:
ldr w17,[x1]
ubfx w15,w17,#16,#8
ldr x11,[x0,x15]
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
smull x11,w11,w12
cmp x11,w11,sxtw
b.ne L_selected_err1
ubfx w14,w17,#8,#8
str x11,[x0,x14]
add x1,x1,#4
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_26:
ldr w17,[x1]
ubfx w14,w17,#8,#8
ldr x11,[x0,x14]
ubfx w16,w17,#24,#8
ldr x12,[x2,x16]
and x13,x12,#255
ldr x13,[x0,x13]
adds w11,w11,w13
b.vs L_selected_err1
sxtw x11,w11
ubfx w14,w17,#8,#8
str x11,[x0,x14]
cmp x8,#0
b.eq L_selected_err5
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
L_selected_27:
ldr w17,[x1]
cmp x8,#0
b.eq L_selected_err2
sub x8,x8,#1
cmp x9,#0
b.eq L_selected_err3
sub x9,x9,#1
ubfx w14,w17,#8,#8
ldr x11,[x2,x14]
add x12,x1,#4
str x12,[sp,#-16]!
add x1,x7,x11
ldrb w17,[x1]
ldr x17,[x6,x17,lsl #3]
br x17
L_selected_err1:
mov w11,#1
b L_selected_done
L_selected_err2:
mov w11,#2
b L_selected_done
L_selected_err3:
mov w11,#3
b L_selected_done
L_selected_err4:
mov w11,#4
b L_selected_done
L_selected_err5:
mov w11,#5
b L_selected_done
L_selected_done:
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
L_selected_table:
.quad L_selected_0
.quad L_selected_1
.quad L_selected_2
.quad L_selected_3
.quad L_selected_4
.quad L_selected_5
.quad L_selected_6
.quad L_selected_7
.quad L_selected_8
.quad L_selected_9
.quad L_selected_10
.quad L_selected_11
.quad L_selected_12
.quad L_selected_13
.quad L_selected_14
.quad L_selected_15
.quad L_selected_16
.quad L_selected_17
.quad L_selected_18
.quad L_selected_19
.quad L_selected_20
.quad L_selected_21
.quad L_selected_22
.quad L_selected_23
.quad L_selected_24
.quad L_selected_25
.quad L_selected_26
.quad L_selected_27
