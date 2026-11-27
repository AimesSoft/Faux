#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define ROOT(name) \
extern int name(int); \
__attribute__((noinline)) int run_##name(int count) { \
    int total = 0; \
    for (int turn = 0; turn < count; turn++) { \
        int seed = turn % 17 + 1; \
        __asm__ volatile("" : "+r"(seed)); \
        total = (total + name(seed)) % 1000003; \
    } \
    return total; \
}
ROOT(math)
ROOT(calls)
ROOT(fields)

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    int count = atoi(argv[2]);
    int (*run)(int);
    if (!strcmp(argv[1], "math")) run = run_math;
    else if (!strcmp(argv[1], "calls")) run = run_calls;
    else if (!strcmp(argv[1], "fields")) run = run_fields;
    else return 2;
    uint64_t start = clock_gettime_nsec_np(CLOCK_MONOTONIC);
    int total = run(count);
    printf("%llu %d\n", (unsigned long long)(clock_gettime_nsec_np(CLOCK_MONOTONIC)-start), total);
}
