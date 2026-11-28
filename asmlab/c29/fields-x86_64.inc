__asm__ volatile("1:\n\taddl %[b],%[a]\n\tleal -1009(%q[a]),%[t]\n\tcmpl $1009,%[a]\n\tcmovael %[t],%[a]\n\tleal (%q[a],%q[i]),%[b]\n\tleal -1009(%q[b]),%[t]\n\tcmpl $1009,%[b]\n\tcmovael %[t],%[b]\n\tincl %[i]\n\tcmpl %[n],%[i]\n\tjb 1b"
    : [a] "+&r"(first), [b] "+&r"(second), [i] "+&r"(index), [t] "=&r"(temp) : [n] "r"(limit) : "cc");
