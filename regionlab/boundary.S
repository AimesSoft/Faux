.text
.p2align 2
.globl _native_entry
_native_entry:
    ldr w8, [x0]
    add w8, w8, #1
    str w8, [x0]
#ifdef CHECK_STATUS
    mov w0, #0
#endif
    ret
.globl _interp_stub
_interp_stub:
#ifdef CHECK_STATUS
    mov w0, #0
#endif
    ret

.macro sample name, inside, indirect, native
.p2align 6
.globl _\name
_\name:
#ifdef REGISTER_WORK
    stp x19, x20, [sp, #-64]!
    str x24, [sp, #48]
    ldr w24, [x0, #4]
#else
    stp x19, x20, [sp, #-48]!
#endif
    stp x21, x22, [sp, #16]
    stp x23, x30, [sp, #32]
    mov x19, x0
    mov x20, x1
    mov x21, x2
    mov x22, x3
1:
    mov x23, x22
2:
#ifdef REGISTER_WORK
    add w24, w24, #1
#else
    ldr w8, [x19, #4]
    add w8, w8, #1
    str w8, [x19, #4]
#endif
.if \inside
    cross \indirect, \native
.endif
    subs x23, x23, #1
    b.ne 2b
.if !\inside
    cross \indirect, \native
.endif
    subs x21, x21, #1
    b.ne 1b
#ifdef REGISTER_WORK
    str w24, [x19, #4]
    ldr x24, [sp, #48]
#endif
    ldp x23, x30, [sp, #32]
    ldp x21, x22, [sp, #16]
#ifdef REGISTER_WORK
    ldp x19, x20, [sp], #64
#else
    ldp x19, x20, [sp], #48
#endif
    ret
.endm
.macro cross indirect, native
.if \indirect
    ldr x9, [x20]
    mov x0, x19
    blr x9
#ifdef CHECK_STATUS
    cbnz w0, _boundary_failed
#endif
.elseif \native
    ldr w8, [x19]
    add w8, w8, #1
    str w8, [x19]
.endif
.endm
sample outer_open, 0, 1, 0
sample outer_native, 0, 0, 1
sample outer_empty, 0, 0, 0
sample inner_open, 1, 1, 0
sample inner_native, 1, 0, 1
sample inner_empty, 1, 0, 0
#ifdef CHECK_STATUS
_boundary_failed:
    brk #1
#endif
