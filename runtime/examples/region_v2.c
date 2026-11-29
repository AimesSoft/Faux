#include "n3.h"
#include <assert.h>
#include <stdio.h>

typedef struct {
    N3RegionFieldV2 component, mixed, resource, side, absent;
    N3RegionRowV2 row;
    uint64_t page, stamp, seen[4];
    unsigned pc, runs, count;
} Loop;

uint32_t n3_fixture_word(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install, uint64_t value) {
    uint64_t *target;
    const uint32_t status = n3_region_v2_write(ctx, field, entity, install, &target);
    if (status) return status;
    *target = value;
    return N3_OK;
}

uint32_t n3_fixture_hot(const N3RegionContextV2 *ctx, void *data) {
    Loop *loop = data;
    ++loop->runs;
    for (;;) {
        if (loop->pc == 0) {
            if (n3_region_v2_query_page(ctx, &loop->page) == N3_END) break;
            if (n3_region_v2_query_row(ctx, loop->page, &loop->row) == N3_END) continue;
            loop->seen[loop->count++] = loop->row.entity.born;
            loop->stamp = n3_region_v2_query_required(ctx, loop->row, 0);
            assert(n3_region_v2_query_optional(ctx, loop->row, 0) != 0);
            assert(n3_region_v2_check_root(ctx, loop->component, loop->row.entity, loop->stamp) == N3_OK);
            --*ctx->budget;
            --*ctx->fuel;
            loop->pc = 1;
        }
        uint64_t *write;
        if (loop->pc == 1) {
            uint32_t status = n3_region_v2_write(ctx, loop->component, loop->row.entity, loop->stamp, &write);
            if (status) return status;
            write[0] += 10;
            write[1] += 100;
            loop->pc = 2;
        }
        if (loop->pc == 2) {
            uint64_t stamp = n3_region_v2_query_optional(ctx, loop->row, 0);
            uint32_t status = n3_region_v2_write(ctx, loop->mixed, loop->row.entity, stamp, &write);
            if (status) return status;
            *write += 1000;
            loop->pc = 3;
        }
        if (loop->pc == 3) {
            uint32_t status = n3_region_v2_write(ctx, loop->resource, (N3RegionEntityV2){0}, 0, &write);
            if (status) return status;
            ++*write;
            loop->pc = 4;
        }
        uint32_t status = n3_region_v2_write(ctx, loop->side, (N3RegionEntityV2){0}, 0, &write);
        if (status) return status;
        ++*write;
        loop->pc = 0;
    }
    const uint64_t *read = NULL;
    assert(n3_region_v2_read(ctx, loop->absent, (N3RegionEntityV2){0}, 0, &read) == N3_INVALID_LOCATION);
    assert(read == NULL);
    return n3_region_v2_fault(ctx, N3_INVALID_LOCATION, UINT64_C(907), 4);
}

static void command(N3World *world, const char *json) {
    N3Bytes result;
    assert(n3_v1_command(world, (const uint8_t *)json, strlen(json), &result) == N3_OK);
    n3_v1_bytes_free(result);
}

typedef struct { Loop *loop; uint64_t install; uint64_t delta; N3RegionEntityV2 stale; } Readback;
static uint32_t readback(const N3RegionContextV2 *ctx, void *data) {
    Readback *args = data;
    Loop *loop = args->loop;
    const uint64_t *value;
    N3RegionEntityV2 entity = n3_region_v2_entity(ctx, 64);
    assert(n3_region_v2_read(ctx, loop->component, entity, args->install, &value) == N3_OK);
    assert(value[0] == 1 + 10 * args->delta && value[1] == 2 + 100 * args->delta);
    assert(n3_region_v2_read(ctx, loop->component, args->stale, args->install, &value) == N3_INVALID_LOCATION);
    uint64_t stamp = n3_region_v2_component(ctx, loop->mixed.root_column, entity);
    assert(n3_region_v2_read(ctx, loop->mixed, entity, stamp, &value) == N3_OK && *value == 7 + 1000 * args->delta);
    assert(n3_region_v2_read(ctx, loop->resource, entity, 0, &value) == N3_OK && *value == 41 + 2 * args->delta);
    assert(n3_region_v2_read(ctx, loop->side, entity, 0, &value) == N3_OK && *value == 50 + 2 * args->delta);
    return N3_OK;
}

int main(void) {
    N3World *world = n3_v1_new();
    command(world, "{\"Declare\":[{\"Component\":0},{\"base\":{\"Record\":[[0,\"Word\"],[1,\"Word\"]]},\"extensions\":[]}]}");
    command(world, "{\"Declare\":[{\"Component\":1},{\"base\":{\"Record\":[[0,\"Word\"],[1,{\"Array\":\"Word\"}]]},\"extensions\":[]}]}");
    command(world, "{\"Declare\":[{\"Component\":2},{\"base\":\"Unit\",\"extensions\":[]}]}");
    command(world, "{\"Declare\":[{\"Resource\":0},{\"base\":{\"Record\":[[0,\"Word\"]]},\"extensions\":[[1,\"Word\",{\"Word\":50}]]}]}");
    command(world, "{\"Declare\":[{\"Resource\":1},{\"base\":\"Word\",\"extensions\":[]}]}");
    command(world, "{\"Resource\":[0,{\"Record\":{\"0\":{\"Word\":41}}}]}");
    for (unsigned i = 1; i <= 65; ++i) assert(n3_v2_spawn(world) == i);
    N3Root old, root, excluded, replacement;
    N3InstallPlan *install = n3_v2_install_plan(world, 0);
    const uint64_t words[] = {1, 2};
    assert(n3_v2_install_words(world, install, 1, words, 2, &old) == N3_OK);
    assert(n3_v2_install_words(world, install, 64, words, 2, &root) == N3_OK);
    assert(n3_v2_install_words(world, install, 65, words, 2, &excluded) == N3_OK);
    command(world, "{\"Install\":[64,1,{\"Record\":{\"0\":{\"Word\":7},\"1\":{\"Array\":[{\"Word\":99}]}}}]}");
    N3Query *query;
    const char *definition = "{\"required\":[0],\"without\":[2],\"optional\":[1]}";
    assert(n3_v1_query((const uint8_t *)definition, strlen(definition), &query) == N3_OK);
    N3Cursor *cursor = n3_v1_open(world, query);
    uint32_t stale_slot;
    assert(n3_v1_entity_slot(world, old.born, &stale_slot) == N3_OK);
    assert(n3_v2_destroy_root(world, old) == N3_OK);
    assert(n3_v2_destroy_root(world, old) == N3_INVALID_LOCATION);
    uint64_t reused = n3_v2_spawn(world);
    assert(n3_v2_install_words(world, install, reused, words, 2, &replacement) == N3_OK);
    command(world, "{\"Install\":[66,1,{\"Record\":{\"0\":{\"Word\":7},\"1\":{\"Array\":[]}}}]}");
    command(world, "{\"Install\":[65,2,\"Unit\"]}");
    Loop loop = {0};
    N3RegionPlanV2 *plan = n3_v2_region_plan_new(world);
    const uint32_t base[] = {0}, side[] = {1};
    assert(n3_v2_region_link_field(world, plan, N3_COMPONENT, 0, NULL, 0, &loop.component) == N3_OK);
    assert(loop.component.width == 2);
    assert(n3_v2_region_link_field(world, plan, N3_COMPONENT, 1, base, 1, &loop.mixed) == N3_OK);
    assert(n3_v2_region_link_field(world, plan, N3_COMPONENT, 1, side, 1, &loop.mixed) == N3_INVALID_LOCATION);
    assert(n3_v2_region_link_field(world, plan, N3_RESOURCE, 0, base, 1, &loop.resource) == N3_OK);
    assert(n3_v2_region_link_field(world, plan, N3_RESOURCE, 0, side, 1, &loop.side) == N3_OK);
    assert(n3_v2_region_link_field(world, plan, N3_RESOURCE, 1, NULL, 0, &loop.absent) == N3_OK);
    size_t exclusion;
    assert(n3_v2_region_link_component(world, plan, 2, &exclusion) == N3_OK);
    N3RegionFaultV2 fault;
    uint64_t budget = 9, fuel = 7;
    n3_v1_begin(world);
    assert(n3_v2_with_region(world, plan, cursor, &budget, &fuel, &fault, n3_fixture_hot, &loop) == N3_REGION_FAULT);
    assert(loop.runs == 5 && loop.count == 1 && loop.seen[0] == 64);
    assert(budget == 8 && fuel == 6 && fault.site == 907 && fault.operation == 4 && fault.kind == N3_INVALID_LOCATION);
    n3_v1_finish(world, 1);
    Readback args = {&loop, root.install, 0, {old.born, stale_slot}};
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, readback, &args) == N3_OK);

    n3_v1_reopen(world, query, cursor);
    loop.count = loop.runs = 0;
    n3_v1_begin(world);
    assert(n3_v2_with_region(world, plan, cursor, &budget, &fuel, &fault, n3_fixture_hot, &loop) == N3_REGION_FAULT);
    assert(loop.runs == 7 && loop.count == 2 && loop.seen[0] == 64 && loop.seen[1] == reused);
    assert(budget == 6 && fuel == 4);
    args.delta = 1;
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, readback, &args) == N3_OK);
    assert(n3_v2_destroy_root(world, replacement) == N3_OK);
    n3_v1_finish(world, 1);
    assert(n3_v2_destroy_root(world, replacement) == N3_OK);
    args.delta = 0;
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, readback, &args) == N3_OK);
    n3_v2_region_plan_free(plan);
    n3_v1_cursor_free(cursor);
    n3_v1_query_free(query);
    n3_v2_install_plan_free(install);
    n3_v1_free(world);
    puts("区域 v2：冻结查询、跨页写入、四列屏障、计量和撤销通过");
}
