u64 *meter=ctx->meter; u64 offset=pc-ctx->base;
__asm__ volatile("movq %1,(%0)\n\tmovq %2,8(%0)\n\tmovq %3,24(%0)\n\tmovq %4,32(%0)\n\tmovq %5,40(%0)" ::"r"(meter),"r"(budget),"r"(fuel),"r"(offset),"r"(cacheA),"r"(cacheB):"memory"); return 0;
