#include "n3.h"
#include <assert.h>
#include <stdio.h>
#include <time.h>
#ifdef _WIN32
#include <windows.h>
static double now(void) {
    LARGE_INTEGER tick, frequency;
    QueryPerformanceCounter(&tick);
    QueryPerformanceFrequency(&frequency);
    return (double)tick.QuadPart / frequency.QuadPart;
}
#else
static double now(void) {
    struct timespec tick;
    clock_gettime(CLOCK_MONOTONIC, &tick);
    return tick.tv_sec + tick.tv_nsec * 1e-9;
}
#endif

enum { COLUMNS = 32, ROWS = 256, BATCH = 128, SAMPLES = 256, ENTRY_SAMPLES = 65536 };
typedef struct {
    N3InstallPlan *install[COLUMNS];
    uint64_t born[ROWS];
    N3Root installed[BATCH];
    uint32_t operation;
    double elapsed;
} Batch;

typedef struct {
    N3RegionFieldV2 field;
    N3Root roots[ROWS];
    double elapsed;
} Writes;

static uint32_t host(N3World *world, N3RegionCursorSlotV2 *cursor, uint64_t *budget, uint64_t *fuel,
    N3RegionFaultV2 *fault, uint32_t operation, void *operands, void *data) {
    (void)cursor; (void)budget; (void)fuel; (void)fault;
    Batch *batch = data;
    size_t index = *(const size_t *)operands;
    const uint64_t words[] = {42, 1};
    N3Root root;
    switch (operation) {
    case 0: return N3_OK;
    case 1: n3_v2_spawn(world); return N3_OK;
    case 2: return n3_v2_install_words(world, batch->install[0], batch->born[index + BATCH], words, 2, &root);
    case 3: return n3_v2_destroy(world, batch->born[index]);
    default: return N3_INVALID_LOCATION;
    }
}

static uint32_t entry(const N3RegionContextV2 *ctx, void *data) {
    Batch *batch = data;
    const double start = now();
    for (size_t index = 0; index < BATCH; ++index) {
        uint32_t status = n3_region_v2_host(ctx, batch->operation, &index);
        if (status != N3_OK) return status;
    }
    batch->elapsed = now() - start;
    return N3_OK;
}

static uint32_t write_entry(const N3RegionContextV2 *ctx, void *data) {
    Writes *writes = data;
    const double start = now();
    for (size_t index = 0; index < ROWS; ++index) {
        const N3Root root = writes->roots[index];
        N3RegionEntityV2 entity = n3_region_v2_entity(ctx, root.born);
        uint64_t *target;
        uint32_t status = n3_region_v2_write(ctx, writes->field, entity, root.install, &target);
        if (status != N3_OK) return status;
        *target = index;
    }
    writes->elapsed = now() - start;
    return N3_OK;
}

static uint32_t empty_entry(const N3RegionContextV2 *ctx, void *data) {
    (void)data;
    return (uint32_t)*ctx->budget;
}

static void measure_entries(N3World *world, N3RegionPlanV2 *plan, unsigned columns) {
    uint64_t budget = 0, fuel = 0;
    N3RegionFaultV2 fault;
    n3_v1_begin(world);
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, empty_entry, NULL) == N3_OK);
    for (unsigned round = 0; round < 9; ++round) {
        const double start = now();
        for (size_t sample = 0; sample < ENTRY_SAMPLES; ++sample) {
            assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, empty_entry, NULL) == N3_OK);
        }
        printf("entry %u %.3f\n", columns, (now() - start) * 1e9 / ENTRY_SAMPLES);
    }
    n3_v1_finish(world, 0);
}

static void measure_writes(N3World *world, N3RegionPlanV2 *plan, Batch *batch) {
    Writes writes;
    const uint32_t field = 0;
    assert(n3_v2_region_link_field(world, plan, N3_COMPONENT, 0, &field, 1, &writes.field) == N3_OK);
    memcpy(writes.roots, batch->installed, sizeof(batch->installed));
    for (size_t index = BATCH; index < ROWS; ++index) {
        const uint64_t words[] = {42, 1};
        assert(n3_v2_install_words(world, batch->install[0], batch->born[index], words, 2, &writes.roots[index]) == N3_OK);
    }
    for (uint32_t round = 0; round < 9; ++round) {
        double first = 0, dirty = 0;
        for (size_t sample = 0; sample < SAMPLES; ++sample) {
            uint64_t budget = 0, fuel = 0;
            N3RegionFaultV2 fault;
            n3_v1_begin(world);
            assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, write_entry, &writes) == N3_OK);
            first += writes.elapsed * 1e9 / (ROWS * SAMPLES);
            assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, write_entry, &writes) == N3_OK);
            dirty += writes.elapsed * 1e9 / (ROWS * SAMPLES);
            n3_v1_finish(world, 0);
        }
        printf("write %.3f %.3f\n", first, dirty);
    }
}

int main(void) {
    Batch batch = {0};
    N3World *world = n3_v1_new();
    N3RegionPlanV2 *plan = n3_v2_region_plan_new(world);
    N3RegionCursorSlotV2 *cursor = n3_v2_region_cursor_new();
    for (uint32_t id = 0; id < COLUMNS; ++id) {
        char json[128];
        int length = snprintf(json, sizeof(json),
            "{\"Declare\":[{\"Component\":%u},{\"base\":{\"Record\":[[0,\"Word\"],[1,\"Word\"]]},\"extensions\":[]}]}", id);
        N3Bytes reply;
        assert(n3_v1_command(world, (const uint8_t *)json, (size_t)length, &reply) == N3_OK);
        n3_v1_bytes_free(reply);
        N3RegionFieldV2 field;
        assert(n3_v2_region_link_field(world, plan, N3_COMPONENT, id, NULL, 0, &field) == N3_OK);
        batch.install[id] = n3_v2_install_plan(world, id);
        assert(batch.install[id]);
    }
    for (size_t index = 0; index < ROWS; ++index) {
        uint64_t born = batch.born[index] = n3_v2_spawn(world);
        const uint64_t words[] = {42, 1};
        N3Root root;
        if (index < BATCH) assert(n3_v2_install_words(world, batch.install[0], born, words, 2, &batch.installed[index]) == N3_OK);
        if (index % 64 == 0) {
            for (size_t id = 1; id < COLUMNS; ++id) {
                assert(n3_v2_install_words(world, batch.install[id], born, words, 2, &root) == N3_OK);
            }
        }
    }
    N3RegionPlanV2 *single = n3_v2_region_plan_new(world);
    N3RegionFieldV2 field;
    assert(n3_v2_region_link_field(world, single, N3_COMPONENT, 0, NULL, 0, &field) == N3_OK);
    measure_entries(world, single, 1);
    measure_entries(world, plan, COLUMNS);
    n3_v2_region_plan_free(single);
    for (uint32_t round = 0; round < 9; ++round) {
        double nanos[4] = {0};
        for (uint32_t offset = 0; offset < 4; ++offset) {
            batch.operation = (offset + round) % 4;
            for (size_t sample = 0; sample < SAMPLES; ++sample) {
                uint64_t budget = 0, fuel = 0;
                N3RegionFaultV2 fault;
                n3_v1_begin(world);
                assert(n3_v2_with_region_host(world, plan, cursor, &budget, &fuel, &fault,
                    entry, &batch, host, &batch) == N3_OK);
                nanos[batch.operation] += batch.elapsed * 1e9 / (BATCH * SAMPLES);
                n3_v1_finish(world, 1);
            }
        }
        printf("%.3f %.3f %.3f %.3f\n", nanos[0], nanos[1], nanos[2], nanos[3]);
    }
    measure_writes(world, plan, &batch);
    for (size_t id = 0; id < COLUMNS; ++id) n3_v2_install_plan_free(batch.install[id]);
    n3_v2_region_cursor_free(cursor);
    n3_v2_region_plan_free(plan);
    n3_v1_free(world);
}
