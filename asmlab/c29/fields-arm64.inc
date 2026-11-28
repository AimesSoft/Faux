__asm__ volatile("1:\n\tadd %w[a],%w[a],%w[b]\n\tsubs %w[t],%w[a],#1009\n\tcsel %w[a],%w[t],%w[a],hs\n\tadd %w[b],%w[a],%w[i]\n\tsubs %w[t],%w[b],#1009\n\tcsel %w[b],%w[t],%w[b],hs\n\tadd %w[i],%w[i],#1\n\tcmp %w[i],%w[n]\n\tb.lo 1b"
    : [a] "+&r"(first), [b] "+&r"(second), [i] "+&r"(index), [t] "=&r"(temp) : [n] "r"(limit) : "cc");
