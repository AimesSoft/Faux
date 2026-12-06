#include "n3.h"
#include <assert.h>
#include <stdio.h>

typedef struct {
    N3RegionFieldV2 component, mixed, resource, side, absent;
    uint64_t seen[4];
    unsigned runs, count;
} Loop;

uint32_t n3_fixture_word(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install, uint64_t value) {
    uint64_t *target;
    const uint32_t status = n3_region_v2_write(ctx, field, entity, install, &target);
    if (status) return status;
    *target = value;
    return N3_OK;
}

typedef struct { N3RegionPageV2 *page; uint64_t word; unsigned calls; uint32_t status; } MovePage;
static uint32_t move_page(const N3RegionContextV2 *ctx, size_t column, size_t number) {
    MovePage *move = ctx->callback_data;
    assert(column == 0 && number == 0);
    ++move->calls;
    if (move->status) return move->status;
    move->page->words = &move->word;
    move->page->dirty = 1;
    return N3_OK;
}

static void check_relocated_write(void) {
    uint64_t old = 17, stamp = 1;
    N3RegionPageV2 page = { .stamps = &stamp, .words = &old };
    const N3RegionColumnV2 column = { .pages = &page, .count = 1, .stride = 1 };
    MovePage move = { .page = &page, .status = N3_INVALID_LOCATION };
    const N3RegionCallbacksV2 callbacks = { .backup = move_page };
    const N3RegionContextV2 ctx = { .columns = &column, .callback_data = &move, .callbacks = &callbacks };
    const N3RegionFieldV2 field = { .kind = N3_RESOURCE, .width = 1 };
    const N3RegionEntityV2 entity = {0};
    assert(n3_fixture_word(&ctx, field, entity, 0, 18) == N3_INVALID_LOCATION);
    assert(move.calls == 1 && old == 17 && move.word == 0 && !page.dirty);
    move.status = N3_OK;
    assert(n3_fixture_word(&ctx, field, entity, 0, 19) == N3_OK);
    assert(move.calls == 2 && old == 17 && move.word == 19 && page.dirty);
    assert(n3_fixture_word(&ctx, field, entity, 0, 20) == N3_OK);
    assert(move.calls == 2 && move.word == 20);
    stamp = 0;
    assert(n3_fixture_word(&ctx, field, entity, 0, 21) == N3_INVALID_LOCATION);
    assert(move.calls == 2 && move.word == 20);
}

uint32_t n3_fixture_hot(const N3RegionContextV2 *ctx, void *data) {
    Loop *loop = data;
    ++loop->runs;
    uint64_t page;
    while (n3_region_v2_query_page(ctx, &page) == N3_OK) {
        N3RegionRowV2 row;
        if (n3_region_v2_query_row(ctx, page, &row) == N3_END) continue;
        loop->seen[loop->count++] = row.entity.born;
        uint64_t required = n3_region_v2_query_required(ctx, row, 0);
        uint64_t optional = n3_region_v2_query_optional(ctx, row, 0);
        assert(optional != 0);
        assert(n3_region_v2_check_root(ctx, loop->component, row.entity, required) == N3_OK);
        --*ctx->budget;
        --*ctx->fuel;
        uint64_t *write;
        uint32_t status = n3_region_v2_write(ctx, loop->component, row.entity, required, &write);
        if (status) return n3_region_v2_fault(ctx, status, 907, 0);
        write[0] += 10;
        write[1] += 100;
        status = n3_region_v2_write(ctx, loop->mixed, row.entity, optional, &write);
        if (status) return n3_region_v2_fault(ctx, status, 907, 1);
        *write += 1000;
        status = n3_region_v2_write(ctx, loop->resource, (N3RegionEntityV2){0}, 0, &write);
        if (status) return n3_region_v2_fault(ctx, status, 907, 2);
        ++*write;
        status = n3_region_v2_write(ctx, loop->side, (N3RegionEntityV2){0}, 0, &write);
        if (status) return n3_region_v2_fault(ctx, status, 907, 3);
        ++*write;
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

enum { OPEN_QUERY, REPLACE_ENTITY, GROW_WORLD, FAIL_DESTROY };
typedef struct {
    N3RegionFieldV2 field;
    N3Query *query;
    N3InstallPlan *install;
    N3Root old, skipped, replacement, added;
    unsigned runs, calls;
} Hosted;

static uint32_t bridge(N3World *world, N3RegionCursorSlotV2 *cursor, uint64_t *budget, uint64_t *fuel,
    N3RegionFaultV2 *fault, uint32_t op, void *operands, void *data) {
    Hosted *hosted = data;
    (void)fault;
    const uint64_t words[] = {71, 72};
    ++hosted->calls;
    switch (op) {
    case OPEN_QUERY:
        n3_v2_region_cursor_set(world, cursor, hosted->query);
        return N3_OK;
    case REPLACE_ENTITY:
        assert(n3_v2_destroy_root(world, hosted->old) == N3_OK);
        assert(n3_v2_destroy_root(world, hosted->skipped) == N3_OK);
        return n3_v2_install_words(world, hosted->install, n3_v2_spawn(world), words, 2, &hosted->replacement);
    case GROW_WORLD: {
        uint64_t born = 0;
        for (size_t i = 0; i < 192; ++i) born = n3_v2_spawn(world);
        --*budget;
        *fuel -= 2;
        return n3_v2_install_words(world, hosted->install, born, words, 2, &hosted->added);
    }
    case FAIL_DESTROY:
        return n3_v2_destroy_root(world, *(const N3Root *)operands);
    default:
        assert(0);
        return N3_INVALID_LOCATION;
    }
}

uint32_t n3_fixture_hosted(const N3RegionContextV2 *ctx, void *data) {
    Hosted *hosted = data;
    ++hosted->runs;
    assert(n3_region_v2_host(ctx, OPEN_QUERY, NULL) == N3_OK);
    uint64_t page;
    N3RegionRowV2 row;
    assert(n3_region_v2_query_page(ctx, &page) == N3_OK);
    assert(n3_region_v2_query_row(ctx, page, &row) == N3_OK && row.entity.born == hosted->old.born);
    uint64_t install = n3_region_v2_query_required(ctx, row, 0);
    assert(n3_fixture_word(ctx, hosted->field, row.entity, install, 61) == N3_OK);
    assert(n3_region_v2_host(ctx, REPLACE_ENTITY, NULL) == N3_OK);
    const uint64_t *read;
    assert(n3_region_v2_read(ctx, hosted->field, row.entity, install, &read) == N3_INVALID_LOCATION);
    assert(n3_region_v2_query_optional(ctx, row, 0) == 0);
    assert(n3_region_v2_query_page(ctx, &page) == N3_OK);
    assert(n3_region_v2_query_row(ctx, page, &row) == N3_END);
    assert(n3_region_v2_query_page(ctx, &page) == N3_END);
    assert(n3_region_v2_host(ctx, GROW_WORLD, NULL) == N3_OK);
    N3RegionEntityV2 added = n3_region_v2_entity(ctx, hosted->added.born);
    assert(n3_region_v2_read(ctx, hosted->field, added, hosted->added.install, &read) == N3_OK && *read == 71);
    assert(n3_fixture_word(ctx, hosted->field, added, hosted->added.install, 91) == N3_OK);
    assert(n3_region_v2_host(ctx, OPEN_QUERY, NULL) == N3_OK);
    assert(n3_region_v2_query_page(ctx, &page) == N3_OK);
    assert(n3_region_v2_query_row(ctx, page, &row) == N3_OK && row.entity.born == hosted->replacement.born);
    uint32_t status = n3_region_v2_host(ctx, FAIL_DESTROY, &hosted->old);
    assert(status == N3_INVALID_LOCATION);
    return n3_region_v2_fault(ctx, status, 908, 9);
}

static void check_hosted(void) {
    N3World *world = n3_v1_new();
    command(world, "{\"Declare\":[{\"Component\":0},{\"base\":{\"Record\":[[0,\"Word\"],[1,\"Word\"]]},\"extensions\":[]}]}");
    Hosted hosted = {0};
    hosted.install = n3_v2_install_plan(world, 0);
    const uint64_t words[] = {1, 2};
    assert(n3_v2_install_words(world, hosted.install, n3_v2_spawn(world), words, 2, &hosted.old) == N3_OK);
    assert(n3_v2_install_words(world, hosted.install, n3_v2_spawn(world), words, 2, &hosted.skipped) == N3_OK);
    const char *query = "{\"required\":[0],\"without\":[],\"optional\":[0]}";
    assert(n3_v1_query((const uint8_t *)query, strlen(query), &hosted.query) == N3_OK);
    N3RegionPlanV2 *plan = n3_v2_region_plan_new(world);
    assert(n3_v2_region_link_field(world, plan, N3_COMPONENT, 0, NULL, 0, &hosted.field) == N3_OK);
    N3RegionCursorSlotV2 *cursor = n3_v2_region_cursor_new();
    N3RegionFaultV2 fault;
    uint64_t budget = 9, fuel = 7;
    n3_v1_begin(world);
    assert(n3_v2_with_region_host(world, plan, cursor, &budget, &fuel, &fault,
        n3_fixture_hosted, &hosted, bridge, &hosted) == N3_REGION_FAULT);
    assert(hosted.runs == 1 && hosted.calls == 5 && budget == 8 && fuel == 5);
    assert(fault.site == 908 && fault.operation == 9 && fault.kind == N3_INVALID_LOCATION);
    n3_v1_finish(world, 1);
    uint64_t *restored;
    assert(n3_v1_words(world, hosted.old, 0, 0, &restored) == N3_OK && restored[0] == 1 && restored[1] == 2);
    assert(n3_v1_words(world, hosted.skipped, 0, 0, &restored) == N3_OK);
    assert(n3_v1_words(world, hosted.added, 0, 0, &restored) == N3_INVALID_LOCATION);
    n3_v2_region_cursor_free(cursor);
    n3_v1_query_free(hosted.query);
    n3_v2_install_plan_free(hosted.install);
    n3_v2_region_plan_free(plan);
    n3_v1_free(world);
    puts("区域 v2 宿主：1 次入口、5 次回调，拓扑扩容、冻结查询、计量、故障和撤销通过");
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

typedef struct { N3RegionSumV2 field; N3RegionFieldV2 generic; N3RegionEntityV2 entity; uint64_t install; } SumRead;

static uint32_t read_sum(const N3RegionContextV2 *ctx, void *data) {
    const SumRead *sum = data;
    const uint64_t *words = NULL;
    assert(n3_region_v2_check_sum_root(ctx, sum->field, sum->entity, sum->install) == N3_OK);
    assert(n3_region_v2_read_sum(ctx, sum->field, sum->entity, sum->install + 1, &words) == N3_INVALID_LOCATION);
    assert(words == NULL);
    assert(n3_region_v2_read_sum(ctx, sum->field, sum->entity, sum->install, &words) == N3_OK);
    assert(words[0] == 7 && words[1] == 41);
    assert(n3_region_v2_read(ctx, sum->generic, sum->entity, sum->install, &words) == N3_OK);
    assert(words[0] == 7 && words[1] == 41);
    uint64_t *target = NULL;
    assert(n3_region_v2_write(ctx, sum->generic, sum->entity, sum->install, &target) == N3_INVALID_LOCATION);
    assert(target == NULL);
    return N3_OK;
}

static void check_sum(void) {
    N3World *world = n3_v1_new();
    command(world, "{\"Declare\":[{\"Component\":0},{\"base\":{\"Record\":[[1,{\"Sum\":[[7,\"Word\"],[9,\"Unit\"]]}]]},\"extensions\":[]}]}");
    const uint64_t born = n3_v2_spawn(world);
    command(world, "{\"Install\":[1,0,{\"Record\":{\"1\":{\"Case\":[7,{\"Word\":41}]}}}]}");
    N3RegionPlanV2 *plan = n3_v2_region_plan_new(world);
    SumRead sum = {.entity = {.born = born}};
    assert(n3_v1_entity_slot(world, born, &sum.entity.slot) == N3_OK);
    const uint32_t path[] = {1};
    assert(n3_v2_region_link_field(world, plan, N3_COMPONENT, 0, path, 1, &sum.generic) == N3_OK);
    assert(n3_v2_region_link_sum(world, plan, N3_COMPONENT, 0, path, 1, &sum.field) == N3_OK);
    N3Root root;
    assert(n3_v1_component(world, born, 0, &root) == N3_OK);
    sum.install = root.install;
    uint64_t budget = 9, fuel = 7;
    N3RegionFaultV2 fault;
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, read_sum, &sum) == N3_OK);
    assert(budget == 9 && fuel == 7);
    n3_v2_region_plan_free(plan);
    n3_v1_free(world);
}

typedef struct { N3RegionArrayV2 array; N3RegionFieldV2 literal; uint64_t expected, replacement; } ArrayWrite;

uint32_t n3_fixture_array(const N3RegionContextV2 *ctx, N3RegionArrayV2 array, int32_t index, const uint64_t *words) {
    uint32_t status = n3_region_v2_check_array_root(ctx, array);
    if (status) return n3_region_v2_fault(ctx, status, 910, 0);
    N3RegionElementV2 element;
    status = n3_region_v2_array_index(ctx, array, index, &element);
    if (status) return n3_region_v2_fault(ctx, status, 910, 1);
    uint64_t *target;
    status = n3_region_v2_array_write(ctx, array, element, &target);
    if (status) return n3_region_v2_fault(ctx, status, 910, 2);
    for (size_t word = 0; word < array.width; ++word) target[word] = words[word];
    return N3_OK;
}

static uint32_t array_entry(const N3RegionContextV2 *ctx, void *data) {
    const ArrayWrite *args = data;
    const uint64_t replacement[] = {args->replacement, 45};
    const uint64_t *words;
    const N3RegionEntityV2 unused = {0};
    /* Resource 只留下静态根，安装检查在 Read 点。 */
    assert(n3_region_v2_read(ctx, args->literal, unused, 0, &words) == N3_OK && *words == args->expected);
    N3RegionElementV2 element;
    assert(n3_region_v2_array_index(ctx, args->array, -1, &element) == N3_INVALID_LOCATION);
    assert(n3_region_v2_array_index(ctx, args->array, 1, &element) == N3_INVALID_LOCATION);
    /* 读不备份：事务内父页未脏时数组页没有写指针，只读字仍给出当前值。 */
    assert(n3_region_v2_array_index(ctx, args->array, 0, &element) == N3_OK);
    const uint64_t *values;
    assert(n3_region_v2_array_read(ctx, args->array, element, &values) == N3_OK);
    assert(args->expected == 34 ? values[0] == 34 && values[1] == 45 : values[0] == 2 && values[1] == 1);
    N3RegionElementV2 stale = element;
    stale.epoch += 1;
    assert(n3_region_v2_check_array_element(ctx, args->array, stale) == N3_INVALID_LOCATION);
    assert(n3_region_v2_array_read(ctx, args->array, stale, &values) == N3_INVALID_LOCATION);
    stale = element;
    stale.stamp += 1;
    assert(n3_region_v2_array_read(ctx, args->array, stale, &values) == N3_INVALID_LOCATION);
    assert(n3_fixture_array(ctx, args->array, 0, replacement) == N3_OK);
    /* 写不换见证，旧元素见证在写后仍可读到新值；写可能经过备份回调，所以重取地址。 */
    assert(n3_region_v2_check_array_element(ctx, args->array, element) == N3_OK);
    assert(n3_region_v2_array_read(ctx, args->array, element, &values) == N3_OK);
    assert(values[0] == args->replacement && values[1] == 45);
    assert(n3_region_v2_array_index(ctx, args->array, 0, &element) == N3_OK);
    uint64_t *target;
    assert(n3_region_v2_array_write(ctx, args->array, element, &target) == N3_OK);
    assert(target[0] == args->replacement && target[1] == 45);
    uint64_t *literal;
    assert(n3_region_v2_write(ctx, args->literal, unused, 0, &literal) == N3_OK);
    *literal = args->replacement;
    return N3_OK;
}

static uint32_t missing_literal(const N3RegionContextV2 *ctx, void *data) {
    const N3RegionFieldV2 *field = data;
    const uint64_t *words = NULL;
    const uint32_t status = n3_region_v2_read(ctx, *field, (N3RegionEntityV2){0}, 0, &words);
    return status ? n3_region_v2_fault(ctx, status, 911, 1) : N3_OK;
}

static void check_array(void) {
    N3World *world = n3_v1_new();
    command(world, "{\"Declare\":[{\"Resource\":0},{\"base\":{\"Record\":[[1,{\"Array\":{\"Record\":[[3,\"Word\"],[2,\"Word\"]]}}]]},\"extensions\":[]}]}");
    command(world, "{\"Declare\":[{\"Resource\":1},{\"base\":\"Word\",\"extensions\":[]}]}");
    command(world, "{\"Resource\":[0,{\"Record\":{\"1\":{\"Array\":[{\"Record\":{\"2\":{\"Word\":1},\"3\":{\"Word\":2}}}]}}}]}");
    N3RegionPlanV2 *plan = n3_v2_region_plan_new(world);
    const uint32_t path[] = {1};
    ArrayWrite args = {.expected = 11, .replacement = 34};
    assert(n3_v2_region_link_array(world, plan, 0, path, 1, &args.array) == N3_OK && args.array.width == 2);
    size_t offset, width;
    const uint32_t element_field[] = {2};
    assert(n3_v2_region_array_element_extent(world, plan, args.array, element_field, 1, &offset, &width) == N3_OK);
    assert(offset == 1 && width == 1);
    assert(n3_v2_region_link_field(world, plan, N3_RESOURCE, 1, NULL, 0, &args.literal) == N3_OK);
    N3RegionFaultV2 fault;
    uint64_t budget = 9, fuel = 7;
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, missing_literal, &args.literal) == N3_REGION_FAULT);
    assert(fault.kind == N3_INVALID_LOCATION && fault.site == 911 && fault.operation == 1);
    command(world, "{\"Resource\":[1,{\"Word\":11}]}");
    n3_v1_begin(world);
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, array_entry, &args) == N3_OK);
    n3_v1_finish(world, 1);
    n3_v1_begin(world);
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, array_entry, &args) == N3_OK);
    n3_v1_finish(world, 0);
    args.expected = 34;
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, array_entry, &args) == N3_OK);
    assert(budget == 9 && fuel == 7);
    n3_v2_region_plan_free(plan);
    n3_v1_free(world);
}

/* ---- 资源数组区内追加对抗测试 ---- */
static const char *PUSH_ARRAY_PLACE = "{\"root\":{\"Resource\":0},\"path\":[[{\"Field\":1},[0,0]]]}";

static void push_edit(N3World *world, const char *operation) {
    char json[512];
    snprintf(json, sizeof json, "{\"Edit\":[%s,%s]}", PUSH_ARRAY_PLACE, operation);
    command(world, json);
}

typedef struct {
    const N3RegionCallbacksV2 *real;
    unsigned pushes, array_backups, backups, hosts;
} PushCounter;
static PushCounter push_counter;

static uint32_t counted_array_push(const N3RegionContextV2 *ctx, size_t array, const uint64_t *item) {
    ++push_counter.pushes;
    return push_counter.real->array_push(ctx, array, item);
}
static uint32_t counted_array_backup(const N3RegionContextV2 *ctx, size_t array, size_t number) {
    ++push_counter.array_backups;
    return push_counter.real->array_backup(ctx, array, number);
}
static uint32_t counted_page_backup(const N3RegionContextV2 *ctx, size_t column, size_t number) {
    ++push_counter.backups;
    return push_counter.real->backup(ctx, column, number);
}
static uint32_t counted_host_call(const N3RegionContextV2 *ctx, uint32_t operation, void *operands) {
    ++push_counter.hosts;
    return push_counter.real->host(ctx, operation, operands);
}

typedef struct PushFixture PushFixture;
typedef uint32_t (*PushBody)(const N3RegionContextV2 *, PushFixture *);
struct PushFixture {
    N3World *world;
    N3RegionPlanV2 *plan;
    N3RegionArrayV2 array, words, units, absent;
    N3RegionFieldV2 scalar;
    PushBody body;
    uint64_t stamps[512];
    size_t len;
    const uint64_t *saved_words;
    N3RegionFaultV2 last_fault;
};

static uint32_t push_counted_entry(const N3RegionContextV2 *ctx, void *data) {
    N3RegionContextV2 local = *ctx;
    N3RegionCallbacksV2 wrapped = *ctx->callbacks;
    push_counter = (PushCounter){ .real = ctx->callbacks };
    wrapped.array_push = counted_array_push;
    wrapped.array_backup = counted_array_backup;
    wrapped.backup = counted_page_backup;
    if (wrapped.host) wrapped.host = counted_host_call;
    local.callbacks = &wrapped;
    PushFixture *fixture = data;
    return fixture->body(&local, fixture);
}

static uint32_t push_bridge(N3World *world, N3RegionCursorSlotV2 *cursor, uint64_t *budget, uint64_t *fuel,
    N3RegionFaultV2 *fault, uint32_t op, void *operands, void *data) {
    (void)cursor; (void)budget; (void)fuel; (void)fault; (void)data;
    assert(op == 0);
    push_edit(world, operands);
    return N3_OK;
}

static uint32_t run_push(PushFixture *fixture, PushBody body) {
    uint64_t budget = 1000, fuel = 1000;
    N3RegionCursorSlotV2 *cursor = n3_v2_region_cursor_new();
    fixture->body = body;
    uint32_t status = n3_v2_with_region_host(fixture->world, fixture->plan, cursor, &budget, &fuel,
        &fixture->last_fault, push_counted_entry, fixture, push_bridge, fixture);
    n3_v2_region_cursor_free(cursor);
    assert(budget == 1000 && fuel == 1000);
    return status;
}

static size_t push_len_of(const N3RegionContextV2 *ctx, N3RegionArrayV2 array) {
    size_t len = 0;
    assert(n3_region_v2_array_len(ctx, array, &len) == N3_OK);
    return len;
}

static uint32_t push_pair(const N3RegionContextV2 *ctx, PushFixture *fixture, uint64_t first, uint64_t second) {
    const uint64_t item[2] = {first, second};
    return n3_region_v2_array_push(ctx, fixture->array, item);
}

static uint64_t push_stamp_at(const N3RegionContextV2 *ctx, N3RegionArrayV2 array, int32_t index) {
    N3RegionElementV2 element;
    assert(n3_region_v2_array_index(ctx, array, index, &element) == N3_OK);
    return element.stamp;
}

static void push_read_pair(const N3RegionContextV2 *ctx, N3RegionArrayV2 array, int32_t index, uint64_t *out) {
    N3RegionElementV2 element;
    const uint64_t *words;
    assert(n3_region_v2_array_index(ctx, array, index, &element) == N3_OK);
    assert(n3_region_v2_array_read(ctx, array, element, &words) == N3_OK);
    out[0] = words[0];
    out[1] = words[1];
}

static uint32_t push_append_200(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    assert(push_len_of(ctx, fixture->array) == 0);
    uint64_t before = *ctx->witness;
    for (uint64_t i = 0; i < 200; ++i) assert(push_pair(ctx, fixture, i, 1000 + i) == N3_OK);
    assert(push_len_of(ctx, fixture->array) == 200);
    assert(push_counter.pushes == 4);
    for (int32_t i = 0; i < 200; ++i) {
        uint64_t pair[2];
        push_read_pair(ctx, fixture->array, i, pair);
        assert(pair[0] == (uint64_t)i && pair[1] == 1000 + (uint64_t)i);
        assert(push_stamp_at(ctx, fixture->array, i) == before + 1 + (uint64_t)i);
    }
    assert(*ctx->witness == before + 200);
    return N3_OK;
}

static uint32_t push_observe(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    assert(n3_region_v2_check_array_parent(ctx, fixture->array) == N3_OK);
    fixture->len = push_len_of(ctx, fixture->array);
    for (size_t i = 0; i < fixture->len && i < 512; ++i) {
        fixture->stamps[i] = push_stamp_at(ctx, fixture->array, (int32_t)i);
    }
    return N3_OK;
}

static uint32_t push_pop_then_push(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    N3RegionElementV2 first, last;
    assert(n3_region_v2_array_index(ctx, fixture->array, 0, &first) == N3_OK);
    assert(n3_region_v2_array_index(ctx, fixture->array, 199, &last) == N3_OK);
    assert(n3_region_v2_host(ctx, 0, "{\"Erase\":199}") == N3_OK);
    assert(n3_region_v2_check_array_element(ctx, fixture->array, last) == N3_INVALID_LOCATION);
    assert(push_pair(ctx, fixture, 7, 7) == N3_OK);
    assert(push_len_of(ctx, fixture->array) == 200);
    assert(n3_region_v2_check_array_element(ctx, fixture->array, last) == N3_INVALID_LOCATION);
    assert(push_stamp_at(ctx, fixture->array, 199) != last.stamp);
    assert(n3_region_v2_check_array_element(ctx, fixture->array, first) == N3_OK);
    return N3_OK;
}

static uint32_t push_pop_to_page_edge(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    N3RegionElementV2 edge;
    assert(n3_region_v2_array_index(ctx, fixture->array, 192, &edge) == N3_OK);
    char erase[32];
    for (int i = 199; i >= 192; --i) {
        snprintf(erase, sizeof erase, "{\"Erase\":%d}", i);
        assert(n3_region_v2_host(ctx, 0, erase) == N3_OK);
    }
    assert(push_len_of(ctx, fixture->array) == 192);
    assert(ctx->arrays[fixture->array.index].tail.limit <= 192);
    unsigned before = push_counter.pushes;
    assert(push_pair(ctx, fixture, 8, 8) == N3_OK);
    assert(push_counter.pushes == before + 1);
    assert(n3_region_v2_check_array_element(ctx, fixture->array, edge) == N3_INVALID_LOCATION);
    assert(push_pair(ctx, fixture, 9, 9) == N3_OK);
    assert(push_counter.pushes == before + 1);
    return N3_OK;
}

static uint32_t push_save_tail(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    const N3RegionArrayViewV2 *view = &ctx->arrays[fixture->array.index];
    assert(view->tail.limit > *view->len);
    fixture->saved_words = view->tail.words;
    return N3_OK;
}

static uint32_t push_after_begin(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    const N3RegionArrayViewV2 *view = &ctx->arrays[fixture->array.index];
    assert(view->tail.limit == 0);
    assert(push_pair(ctx, fixture, 77, 77) == N3_OK);
    assert(push_counter.pushes == 1);
    view = &ctx->arrays[fixture->array.index];
    assert(view->tail.words != fixture->saved_words);
    for (int i = 0; i < 5; ++i) assert(push_pair(ctx, fixture, 78, 78) == N3_OK);
    assert(push_counter.pushes == 1);
    return N3_OK;
}

static uint32_t push_across_page_boundary(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    /* 填满第 0 页（长度 64），记录尾页地址；追加第 65 个后尾页换址且新元素落在新页。 */
    for (uint64_t i = 0; i < 64; ++i) {
        const uint64_t word = 500 + i;
        assert(n3_region_v2_array_push(ctx, fixture->words, &word) == N3_OK);
    }
    const N3RegionArrayViewV2 *view = &ctx->arrays[fixture->words.index];
    assert(*view->len == 64 && view->tail.limit == 64);
    const uint64_t *page0_words = view->tail.words;
    const uint64_t extra = 9999;
    assert(n3_region_v2_array_push(ctx, fixture->words, &extra) == N3_OK);
    view = &ctx->arrays[fixture->words.index];
    assert(*view->len == 65 && view->tail.limit == 128);
    assert(view->tail.words != page0_words);
    assert(view->pages[1].values[0] == 9999 && view->pages[0].values[63] == 563);
    return N3_OK;
}

static uint32_t push_interleaved(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    size_t len = push_len_of(ctx, fixture->array);
    N3RegionElementV2 head;
    assert(n3_region_v2_array_index(ctx, fixture->array, 0, &head) == N3_OK);
    for (int i = 0; i < 3; ++i) assert(push_pair(ctx, fixture, 100 + (uint64_t)i, 0) == N3_OK);
    uint64_t region_stamp = push_stamp_at(ctx, fixture->array, (int32_t)len + 2);
    char insert[160];
    snprintf(insert, sizeof insert, "{\"Insert\":[%zu,{\"Record\":{\"2\":{\"Word\":0},\"3\":{\"Word\":103}}}]}", len + 3);
    assert(n3_region_v2_host(ctx, 0, insert) == N3_OK);
    uint64_t host_stamp = push_stamp_at(ctx, fixture->array, (int32_t)len + 3);
    assert(host_stamp > region_stamp);
    assert(push_pair(ctx, fixture, 104, 0) == N3_OK);
    assert(push_stamp_at(ctx, fixture->array, (int32_t)len + 4) > host_stamp);
    for (int32_t i = 0; i < 5; ++i) {
        uint64_t pair[2];
        push_read_pair(ctx, fixture->array, (int32_t)len + i, pair);
        assert(pair[0] == 100 + (uint64_t)i);
    }
    assert(n3_region_v2_host(ctx, 0, "{\"Insert\":[0,{\"Record\":{\"2\":{\"Word\":0},\"3\":{\"Word\":1}}}]}") == N3_OK);
    assert(n3_region_v2_check_array_element(ctx, fixture->array, head) == N3_INVALID_LOCATION);
    assert(push_pair(ctx, fixture, 105, 0) == N3_OK);
    assert(push_len_of(ctx, fixture->array) == len + 7);
    N3RegionElementV2 some;
    assert(n3_region_v2_array_index(ctx, fixture->array, 3, &some) == N3_OK);
    assert(n3_region_v2_host(ctx, 0, "\"Clear\"") == N3_OK);
    assert(push_len_of(ctx, fixture->array) == 0);
    assert(push_pair(ctx, fixture, 106, 0) == N3_OK);
    assert(push_len_of(ctx, fixture->array) == 1);
    assert(n3_region_v2_check_array_element(ctx, fixture->array, some) == N3_INVALID_LOCATION);
    N3RegionElementV2 zero;
    assert(n3_region_v2_array_index(ctx, fixture->array, 0, &zero) == N3_OK);
    uint64_t old_epoch = ctx->arrays[fixture->array.index].epoch;
    assert(n3_region_v2_host(ctx, 0, "{\"Write\":{\"Array\":[{\"Record\":{\"2\":{\"Word\":0},\"3\":{\"Word\":1}}},{\"Record\":{\"2\":{\"Word\":0},\"3\":{\"Word\":2}}}]}}") == N3_OK);
    assert(ctx->arrays[fixture->array.index].epoch != old_epoch);
    assert(n3_region_v2_check_array_element(ctx, fixture->array, zero) == N3_INVALID_LOCATION);
    assert(push_pair(ctx, fixture, 107, 0) == N3_OK);
    assert(push_len_of(ctx, fixture->array) == 3);
    uint64_t pair[2];
    push_read_pair(ctx, fixture->array, 2, pair);
    assert(pair[0] == 107);
    return N3_OK;
}

static uint32_t push_scalar_then_arrays(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    uint64_t *scalar;
    assert(n3_region_v2_write(ctx, fixture->scalar, (N3RegionEntityV2){0}, 0, &scalar) == N3_OK);
    *scalar = 99;
    assert(push_counter.backups == 1);
    assert(ctx->arrays[fixture->array.index].tail.limit == 0);
    assert(ctx->arrays[fixture->words.index].tail.limit == 0);
    /* 第一个数组首次追加走慢路径，随后走快路径。 */
    assert(push_pair(ctx, fixture, 55, 155) == N3_OK);
    assert(push_counter.pushes == 1);
    assert(push_pair(ctx, fixture, 56, 156) == N3_OK);
    assert(push_counter.pushes == 1);
    /* 同父页第二个数组追加。 */
    for (uint64_t w = 5; w < 8; ++w) {
        assert(n3_region_v2_array_push(ctx, fixture->words, &w) == N3_OK);
    }
    assert(push_counter.pushes == 2);
    /* 再回到第一个数组继续追加并逐个读回两个数组的元素与见证。 */
    assert(push_pair(ctx, fixture, 57, 157) == N3_OK);
    assert(push_pair(ctx, fixture, 58, 158) == N3_OK);
    assert(push_counter.pushes == 2);
    assert(push_len_of(ctx, fixture->array) == 204);
    assert(push_len_of(ctx, fixture->words) == 3);
    uint64_t prev_stamp = push_stamp_at(ctx, fixture->array, 199);
    const uint64_t expected[4] = {55, 56, 57, 58};
    for (int32_t k = 0; k < 4; ++k) {
        uint64_t pair[2];
        push_read_pair(ctx, fixture->array, 200 + k, pair);
        assert(pair[0] == expected[k] && pair[1] == expected[k] + 100);
        uint64_t stamp = push_stamp_at(ctx, fixture->array, 200 + k);
        assert(stamp > prev_stamp);
        prev_stamp = stamp;
    }
    for (int32_t k = 0; k < 3; ++k) {
        N3RegionElementV2 elem;
        const uint64_t *val;
        assert(n3_region_v2_array_index(ctx, fixture->words, k, &elem) == N3_OK);
        assert(n3_region_v2_array_read(ctx, fixture->words, elem, &val) == N3_OK);
        assert(*val == (uint64_t)(5 + k));
    }
    return N3_OK;
}

static uint32_t push_read_scalar_and_lens(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    const uint64_t *value;
    assert(n3_region_v2_read(ctx, fixture->scalar, (N3RegionEntityV2){0}, 0, &value) == N3_OK);
    fixture->stamps[0] = *value;
    fixture->len = push_len_of(ctx, fixture->array);
    fixture->stamps[1] = push_len_of(ctx, fixture->words);
    return N3_OK;
}

static uint32_t push_then_fault(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    for (int i = 0; i < 70; ++i) assert(push_pair(ctx, fixture, 1, 1) == N3_OK);
    return n3_region_v2_fault(ctx, N3_INVALID_LOCATION, 4242, 2);
}

static uint32_t push_absent_parent(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    uint64_t before = *ctx->witness;
    size_t len = 12345;
    assert(n3_region_v2_array_len(ctx, fixture->absent, &len) == N3_INVALID_LOCATION && len == 12345);
    assert(n3_region_v2_array_push(ctx, fixture->absent, (const uint64_t[]){1, 2}) == N3_INVALID_LOCATION);
    assert(*ctx->witness == before && push_counter.pushes == 0);
    return N3_OK;
}

static uint32_t push_zero_width(const N3RegionContextV2 *ctx, PushFixture *fixture) {
    uint64_t before = *ctx->witness;
    for (int i = 0; i < 65; ++i) assert(n3_region_v2_array_push(ctx, fixture->units, NULL) == N3_OK);
    assert(push_len_of(ctx, fixture->units) == 65 && *ctx->witness == before + 65);
    assert(push_counter.pushes == 2);
    assert(push_stamp_at(ctx, fixture->units, 64) == before + 65);
    return N3_OK;
}

static void check_array_len_parent_before_overflow(void) {
    /* 合成上下文校验取长的检查顺序：父失效先报位置失效且不写输出，父有效才返回超限长度。 */
    uint64_t stamp = 0;
    N3RegionPageV2 page = { .stamps = &stamp };
    const N3RegionColumnV2 col = { .pages = &page, .count = 1, .stride = 0 };
    size_t huge = (size_t)INT32_MAX + 1;
    const N3RegionArrayViewV2 view = { .pages = NULL, .len = &huge, .epoch = 1, .tail = {NULL, NULL, 0} };
    const N3RegionContextV2 ctx = { .columns = &col, .arrays = &view };
    const N3RegionArrayV2 arr = { .index = 0, .root_column = 0, .column = 0, .width = 1 };
    size_t out = 777;
    assert(n3_region_v2_array_len(&ctx, arr, &out) == N3_INVALID_LOCATION && out == 777);
    stamp = 1;
    assert(n3_region_v2_array_len(&ctx, arr, &out) == N3_OK && out == huge && out > INT32_MAX);
}

static void check_array_push(void) {
    check_array_len_parent_before_overflow();
    PushFixture fixture = {0};
    fixture.world = n3_v1_new();
    command(fixture.world, "{\"Declare\":[{\"Resource\":0},{\"base\":{\"Record\":[[1,{\"Array\":{\"Record\":[[3,\"Word\"],[2,\"Word\"]]}}],[4,\"Word\"],[5,{\"Array\":\"Word\"}],[6,{\"Array\":{\"Record\":[]}}]]},\"extensions\":[]}]}");
    command(fixture.world, "{\"Declare\":[{\"Resource\":1},{\"base\":{\"Record\":[[1,{\"Array\":{\"Record\":[[3,\"Word\"],[2,\"Word\"]]}}]]},\"extensions\":[]}]}");
    command(fixture.world, "{\"Resource\":[0,{\"Record\":{\"1\":{\"Array\":[]},\"4\":{\"Word\":7},\"5\":{\"Array\":[]},\"6\":{\"Array\":[]}}}]}");
    fixture.plan = n3_v2_region_plan_new(fixture.world);
    const uint32_t array_path[] = {1}, scalar_path[] = {4}, words_path[] = {5}, units_path[] = {6};
    assert(n3_v2_region_link_array(fixture.world, fixture.plan, 0, array_path, 1, &fixture.array) == N3_OK && fixture.array.width == 2);
    assert(n3_v2_region_link_array(fixture.world, fixture.plan, 0, words_path, 1, &fixture.words) == N3_OK && fixture.words.width == 1);
    assert(n3_v2_region_link_array(fixture.world, fixture.plan, 0, units_path, 1, &fixture.units) == N3_OK && fixture.units.width == 0);
    assert(n3_v2_region_link_array(fixture.world, fixture.plan, 1, array_path, 1, &fixture.absent) == N3_OK);
    assert(n3_v2_region_link_field(fixture.world, fixture.plan, N3_RESOURCE, 0, scalar_path, 1, &fixture.scalar) == N3_OK);

    /* 帧内追加 200 个、回滚后再提交 */
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_append_200) == N3_OK);
    n3_v1_finish(fixture.world, 1);
    assert(run_push(&fixture, push_observe) == N3_OK && fixture.len == 0);
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_append_200) == N3_OK);
    n3_v1_finish(fixture.world, 0);
    assert(run_push(&fixture, push_observe) == N3_OK && fixture.len == 200);
    uint64_t committed[200];
    memcpy(committed, fixture.stamps, sizeof committed);

    /* 弹出再追加、弹到整页为空再追加、回滚恢复全部见证 */
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_pop_then_push) == N3_OK);
    n3_v1_finish(fixture.world, 1);
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_pop_to_page_edge) == N3_OK);
    n3_v1_finish(fixture.world, 1);
    assert(run_push(&fixture, push_observe) == N3_OK && fixture.len == 200);
    assert(memcmp(committed, fixture.stamps, sizeof committed) == 0);

    /* 帧外可写尾页进帧撤销；尾页写满跨页换址与回滚 */
    assert(run_push(&fixture, push_save_tail) == N3_OK);
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_after_begin) == N3_OK);
    assert(run_push(&fixture, push_across_page_boundary) == N3_OK);
    n3_v1_finish(fixture.world, 1);
    assert(run_push(&fixture, push_observe) == N3_OK && fixture.len == 200);
    assert(memcmp(committed, fixture.stamps, sizeof committed) == 0);
    assert(run_push(&fixture, push_read_scalar_and_lens) == N3_OK && fixture.stamps[1] == 0);

    /* 回调中宿主交替追加、头插、清空、整值替换，回滚恢复 */
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_interleaved) == N3_OK);
    n3_v1_finish(fixture.world, 1);
    assert(run_push(&fixture, push_observe) == N3_OK && fixture.len == 200);
    assert(memcmp(committed, fixture.stamps, sizeof committed) == 0);

    /* 同父页标量先备份，再交错追加两个数组并回到第一个数组读回，回滚全恢复 */
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_scalar_then_arrays) == N3_OK);
    assert(run_push(&fixture, push_read_scalar_and_lens) == N3_OK && fixture.stamps[0] == 99
        && fixture.len == 204 && fixture.stamps[1] == 3);
    n3_v1_finish(fixture.world, 1);
    assert(run_push(&fixture, push_read_scalar_and_lens) == N3_OK && fixture.stamps[0] == 7
        && fixture.len == 200 && fixture.stamps[1] == 0);

    /* 追加 70 个后区域故障，外壳回滚 */
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_then_fault) == N3_REGION_FAULT);
    assert(fixture.last_fault.site == 4242 && fixture.last_fault.operation == 2
        && fixture.last_fault.kind == N3_INVALID_LOCATION);
    n3_v1_finish(fixture.world, 1);
    assert(run_push(&fixture, push_observe) == N3_OK && fixture.len == 200);
    assert(memcmp(committed, fixture.stamps, sizeof committed) == 0);

    /* 父位置失效与零宽元素 */
    n3_v1_begin(fixture.world);
    assert(run_push(&fixture, push_absent_parent) == N3_OK);
    assert(run_push(&fixture, push_zero_width) == N3_OK);
    n3_v1_finish(fixture.world, 1);

    n3_v2_region_plan_free(fixture.plan);
    n3_v1_free(fixture.world);
    puts("区域 v2 数组追加：快慢路径、弹出、跨页、回调交错、同页备份、故障、空父、零宽均通过");
}

int main(void) {
    check_relocated_write();
    check_hosted();
    check_sum();
    check_array();
    check_array_push();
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
    assert(loop.runs == 1 && loop.count == 1 && loop.seen[0] == 64);
    assert(budget == 8 && fuel == 6 && fault.site == 907 && fault.operation == 4 && fault.kind == N3_INVALID_LOCATION);
    n3_v1_finish(world, 1);
    Readback args = {&loop, root.install, 0, {old.born, stale_slot}};
    assert(n3_v2_with_region(world, plan, NULL, &budget, &fuel, &fault, readback, &args) == N3_OK);

    n3_v1_reopen(world, query, cursor);
    loop.count = loop.runs = 0;
    n3_v1_begin(world);
    assert(n3_v2_with_region(world, plan, cursor, &budget, &fuel, &fault, n3_fixture_hot, &loop) == N3_REGION_FAULT);
    assert(loop.runs == 1 && loop.count == 2 && loop.seen[0] == 64 && loop.seen[1] == reused);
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
