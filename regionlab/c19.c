#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include <time.h>

typedef int (*Handler)(uintptr_t *, const uintptr_t *);
typedef struct { Handler run; const uintptr_t *args; } Step;
uint64_t visits, duration, hits;
uint64_t stamp(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t)now.tv_sec * 1000000000 + now.tv_nsec;
}
int interpret(uintptr_t *frame, const Step *steps) {
    unsigned pc = 16;
    do {
        Step step = steps[pc-16];
        pc = step.run(frame, step.args);
    } while (pc >= 16);
    return pc;
}
typedef int (*Extended)(uintptr_t *, const uintptr_t *, void *, void *, void *, void *);
typedef struct { Extended run; const uintptr_t *args; } ExtendedStep;
int interpret_ext(uintptr_t *frame, const ExtendedStep *steps, void *meter, void *ctx, void *bridge, void *activation) {
    unsigned pc = 16;
    do {
        ExtendedStep step = steps[pc-16];
        pc = step.run(frame,step.args,meter,ctx,bridge,activation);
    } while (pc >= 16);
    return pc;
}
uint64_t patch(const unsigned char *code) {
    uint64_t acc = 0;
    hits++;
    for (;;) switch (*code++) {
        case 0: return acc;
        case 1: acc = *code++; break;
        default: abort();
    }
}
__attribute__((destructor)) static void report(void) {
    fprintf(stderr,"命中 %llu %llu\n", (unsigned long long)hits,(unsigned long long)visits);
}
