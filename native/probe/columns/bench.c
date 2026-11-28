#include "column.h"
#include <assert.h>
#include <stdio.h>
#include <time.h>

enum { SLOTS = 1024, ACCESSES = 4096, REPEATS = 1024 };
static uint64_t words[SLOTS*2], saved[SLOTS*2], stamps[SLOTS], dirty;
static Location places[ACCESSES];
static double now(void) {
    struct timespec tick;
    clock_gettime(CLOCK_MONOTONIC, &tick);
    return tick.tv_sec * 1e9 + tick.tv_nsec;
}
int main(void) {
    Column column = {words, stamps, &dirty, saved, 16, SLOTS};
    Physical ctx = {&column, 0, 0};
    uint64_t out = 123;
    for (size_t index=0; index<ACCESSES; ++index) {
        size_t slot = (index * 719) % SLOTS;
        stamps[slot] = slot + 1;
        places[index] = (Location){0, slot, slot+1, 8};
    }
    assert(!field_batch(&ctx, places, ACCESSES, &out, 1) && dirty == 15);
    finish(&column, 1);
    for (size_t index=0; index<SLOTS*2; ++index) assert(!words[index]);
    assert(!dirty);
    assert(!field_batch(&ctx, places, ACCESSES, &out, 1));
    finish(&column, 0);
    assert(!dirty && words[1] == 3072);
    ++stamps[0];
    assert(field_batch(&ctx, places, 1, &out, 1) == 1 && !dirty);
    stamps[0] = places[0].stamp = 0;
    assert(field_batch(&ctx, places, 1, &out, 0) == 1);
    stamps[0] = places[0].stamp = 1;
    double elapsed[2];
    for (int writing=0; writing<2; ++writing) {
        double start = now();
        for (int iter=0; iter<REPEATS; ++iter) {
            if (field_batch(&ctx, places, ACCESSES, &out, writing)) return 1;
            if (writing) finish(&column, 0);
        }
        elapsed[writing] = (now()-start)/(REPEATS*ACCESSES);
        if (!writing) assert(out == UINT64_C(14678016));
    }
    printf("{\"read_ns\":%.6f,\"write_ns\":%.6f}\n",elapsed[0],elapsed[1]);
}
