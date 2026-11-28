.text
.p2align 6
.globl chain
chain:
    mov $40000000,%ecx
    mov $1,%eax
1:  .rept 8
    imul $17,%rax,%rax
    .endr
    dec %ecx
    jne 1b
    ret
.p2align 6
.globl ticks
ticks:
    lfence
    rdtsc
    shl $32,%rdx
    or %rdx,%rax
    lfence
    ret
