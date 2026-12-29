#include "n3.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
static void command(N3World *world,const char *json){N3Bytes result;assert(n3_v1_command(world,(const uint8_t*)json,strlen(json),&result)==N3_OK);n3_v1_bytes_free(result);}
static void replace_pair(void *called, uint64_t *words, size_t count) {
    assert(count == 2 && words[0] == 19 && words[1] == 23);
    ++*(int *)called;
    words[0] = 91; words[1] = 32;
}
static uint32_t region_example(const N3RegionContext *ctx, void *data) {
    N3Root root = *(N3Root *)data, stale = root;
    uint64_t word = 0;
    ++stale.install;
    N3RegionWord bound = {0, 0, 0};
    N3RegionWordPage page;
    assert(n3_region_bind_word_page(ctx, ctx->count, &page) == N3_INVALID_LOCATION);
    assert(n3_region_bind_word_page(ctx, 0, &page) == N3_OK);
    assert(n3_region_bind_word(ctx, 0, stale, &bound) == N3_INVALID_LOCATION && bound.install == 0);
    assert(n3_region_bind_word(ctx, ctx->count, root, &bound) == N3_INVALID_LOCATION);
    assert(n3_region_bind_word(ctx, 0, root, &bound) == N3_OK);
    assert(n3_region_load_word(ctx, bound, &word) == N3_OK && word == 23);
    assert(n3_region_store(ctx, 0, stale, 71) == N3_INVALID_LOCATION && !*ctx->dirty);
    assert(n3_region_load(ctx, 0, root, &word) == N3_OK && word == 23);
    --*ctx->budget;
    assert(n3_region_store_page_word(&page, bound, 30) == N3_OK && *ctx->dirty == 1);
    if (ctx->count == 2) {
        assert(n3_region_load(ctx, 1, root, &word) == N3_OK && word == 30);
        assert(n3_region_store(ctx, 1, root, 29) == N3_OK && *ctx->dirty == 1);
    }
    return n3_region_store_word(ctx, bound, 31);
}
enum { REGION_COLUMNS = 66 };
typedef struct { N3Root roots[REGION_COLUMNS]; size_t parity; } WideRegion;
static uint32_t region_partial_write(const N3RegionContext *ctx, void *data) {
    WideRegion *test = data;
    assert(ctx->count == REGION_COLUMNS);
    for (size_t index = test->parity; index < ctx->count; index += 2) {
        uint64_t initial;
        assert(n3_region_load(ctx, index, test->roots[index], &initial) == N3_OK && initial == index);
        assert(n3_region_store(ctx, index, test->roots[index], initial + 100) == N3_OK);
    }
    return test->parity ? N3_INVALID_LOCATION : N3_OK;
}
static void region_scratch_reuse(void) {
    N3World *world = n3_v1_new();
    N3RegionPlan *plan = n3_v1_region_plan_new();
    N3FieldSpan *fields[REGION_COLUMNS];
    WideRegion test = {0};
    command(world, "\"Spawn\"");
    for (unsigned index = 0; index < REGION_COLUMNS; ++index) {
        char text[160];
        uint32_t field = 0;
        const char *layout = index % 2 ? "{\"Record\":[[0,\"Word\"],[1,\"Word\"]]}" : "\"Word\"";
        snprintf(text, sizeof text, "{\"Declare\":[{\"Component\":%u},{\"base\":%s,\"extensions\":[]}]}", index, layout);
        command(world, text);
        if (index % 2) {
            snprintf(text, sizeof text, "{\"Install\":[1,%u,{\"Record\":{\"0\":{\"Word\":%u},\"1\":{\"Word\":0}}}]}", index, index);
        } else {
            snprintf(text, sizeof text, "{\"Install\":[1,%u,{\"Word\":%u}]}", index, index);
        }
        command(world, text);
        assert(n3_v1_component(world, 1, index, &test.roots[index]) == N3_OK);
        assert(n3_v1_link_field(world, index, &field, index % 2, &fields[index]) == N3_OK);
        n3_v1_region_bind(plan, fields[index], 0);
    }
    for (test.parity = 0; test.parity < 2; ++test.parity) {
        uint64_t budget = 0, fuel = 0;
        n3_v1_begin(world);
        assert(n3_v1_with_region(world, plan, &budget, &fuel, region_partial_write, &test)
            == (test.parity ? N3_INVALID_LOCATION : N3_OK));
        for (unsigned index = 0; index < REGION_COLUMNS; ++index) {
            uint64_t value;
            assert(n3_v1_load_word(world, test.roots[index], fields[index], &value) == N3_OK);
            assert(value == index + (index % 2 == test.parity ? 100 : 0));
        }
        test.parity ^= 1;
        assert(n3_v1_with_region(world, plan, &budget, &fuel, region_partial_write, &test)
            == (test.parity ? N3_INVALID_LOCATION : N3_OK));
        test.parity ^= 1;
        n3_v1_finish(world, 1);
        for (unsigned index = 0; index < REGION_COLUMNS; ++index) {
            uint64_t value;
            assert(n3_v1_load_word(world, test.roots[index], fields[index], &value) == N3_OK && value == index);
        }
    }
    n3_v1_region_plan_free(plan);
    for (unsigned index = 0; index < REGION_COLUMNS; ++index) n3_v1_field_free(fields[index]);
    n3_v1_free(world);
}
static void invalid_input(void) {
    N3World *world = n3_v1_new();
    N3Reference *reference = n3_v1_reference_new();
    N3Bytes reply = {NULL, 77};
    N3Query *query = NULL;
    N3Snapshot *snapshot = NULL;
    assert(n3_v1_command(world, NULL, 0, &reply) == N3_INVALID_JSON);
    assert(n3_v1_reference_command(reference, NULL, 0, &reply) == N3_INVALID_JSON);
    assert(n3_v1_query(NULL, 0, &query) == N3_INVALID_JSON);
    assert(n3_v1_snapshot(world, NULL, 0, &snapshot) == N3_INVALID_JSON);
    assert(!query && !snapshot && !reply.data && reply.len == 77);
    n3_v1_reference_free(reference);

    command(world, "{\"Declare\":[{\"Resource\":7},{\"base\":\"Word\",\"extensions\":[]}]}");
    command(world, "{\"Resource\":[7,{\"Word\":42}]}");
    command(world, "{\"Declare\":[{\"Resource\":8},{\"base\":{\"Array\":\"Word\"},\"extensions\":[]}]}");
    command(world, "{\"Resource\":[8,{\"Array\":[{\"Word\":9}]}]}");
    command(world, "{\"Declare\":[{\"Resource\":9},{\"base\":{\"Map\":\"Word\"},\"extensions\":[]}]}");
    command(world, "{\"Resource\":[9,{\"Map\":{\"1\":{\"Word\":13}}}]}");
    N3Root invalid = {0, 0, 7, 99}, scalar = {0, 0, 7, N3_RESOURCE};
    N3Root array = {0, 0, 8, N3_RESOURCE}, map = {0, 0, 9, N3_RESOURCE};
    uint64_t *words = NULL, word = 55;
    size_t len = 42;
    assert(n3_v1_words(world, invalid, 0, 0, &words) == N3_INVALID_LOCATION);
    assert(n3_v1_array(world, invalid, 0, 0, &words, &len) == N3_INVALID_LOCATION);
    assert(n3_v1_key(world, invalid, 1, &word) == N3_INVALID_LOCATION);
    assert(n3_v1_array(world, scalar, 0, 0, &words, &len) == N3_INVALID_LOCATION);
    assert(n3_v1_key(world, scalar, 1, &word) == N3_INVALID_LOCATION);
    assert(n3_v1_array(world, map, 0, 0, &words, &len) == N3_INVALID_LOCATION);
    assert(n3_v1_key(world, array, 1, &word) == N3_INVALID_LOCATION);
    assert(!words && len == 42 && word == 55);
    assert(n3_v1_array(world, array, 0, 0, &words, &len) == N3_OK);
    assert(len == 1 && words[0] == 9);
    assert(n3_v1_key(world, map, 1, &word) == N3_OK && word == 13);
    const uint8_t missing[] = "{\"root\":{\"Resource\":99},\"path\":[]}";
    const uint8_t source[] = "{\"root\":{\"Resource\":8},\"path\":[]}";
    const uint8_t destination[] = "{\"root\":{\"Resource\":7},\"path\":[]}";
    assert(n3_v1_snapshot(world, missing, sizeof(missing) - 1, &snapshot) == N3_INVALID_LOCATION);
    assert(!snapshot);
    assert(n3_v1_snapshot(world, source, sizeof(source) - 1, &snapshot) == N3_OK);
    assert(n3_v1_assign(world, destination, sizeof(destination) - 1, snapshot) == N3_INVALID_LOCATION);
    assert(n3_v1_words(world, scalar, 0, 0, &words) == N3_OK && words[0] == 42);
    assert(n3_v1_assign(world, source, sizeof(source) - 1, snapshot) == N3_OK);
    n3_v1_snapshot_free(snapshot);
    n3_v1_free(world);
}
static void typed(void) {
    invalid_input();
    N3World *world = n3_v1_new();
    uint32_t width = 2;
    N3FrameSchema *schema = n3_v1_frame_schema(&width, 1);
    uint64_t id = n3_v1_frame_open(world, schema), pair[] = {19,23}, out = 77;
    n3_v1_frame_schema_free(schema);
    N3FramePlace old, current;
    assert(n3_v1_frame_init(world,id,0,pair,2,&old) == N3_OK);
    n3_v1_begin(world);
    assert(n3_v1_frame_init(world,id,0,pair,2,&current) == N3_OK);
    assert(n3_v1_frame_load(world,old,&out) == N3_INVALID_LOCATION && out == 77);
    assert(n3_v1_frame_close(world,id) == N3_OK);
    n3_v1_finish(world,1);
    old.offset = 1;
    assert(n3_v1_frame_load(world,old,&out) == N3_OK && out == 23);
    assert(n3_v1_frame_store(world,current,0) == N3_INVALID_LOCATION);
    assert(n3_v1_frame_close(world,id) == N3_OK);
    command(world,"{\"Declare\":[{\"Component\":7},{\"base\":{\"Record\":[[1,\"Word\"],[2,\"Word\"]]},\"extensions\":[]}]}");
    command(world,"\"Spawn\"");
    const char *install = "{\"Install\":[1,7,{\"Record\":{\"1\":{\"Word\":19},\"2\":{\"Word\":23}}}]}";
    command(world,install);
    N3Root root;
    N3FieldSpan *whole, *field;
    assert(n3_v1_component(world,1,7,&root) == N3_OK);
    assert(n3_v1_link_field(world,7,NULL,0,&whole) == N3_OK);
    assert(n3_v1_link_field(world,7,&width,1,&field) == N3_OK);
    int called = 0;
    uint64_t budget = 10, fuel = 8;
    n3_v1_begin(world);
    assert(n3_v1_with_region_page(world,field,0,&budget,&fuel,region_example,&root) == N3_OK);
    assert(budget == 9 && fuel == 8 && n3_v1_load_word(world,root,field,&out) == N3_OK && out == 31);
    assert(n3_v1_store_word(world,root,field,90) == N3_OK);
    n3_v1_finish(world,1);
    assert(n3_v1_load_word(world,root,field,&out) == N3_OK && out == 23);
    uint32_t slot;
    assert(n3_v1_entity_slot(world,root.born,&slot) == N3_OK);
    N3RegionPlan *plan = n3_v1_region_plan_new();
    n3_v1_region_bind(plan,field,slot / 64);
    n3_v1_region_bind(plan,field,slot / 64);
    n3_v1_begin(world);
    assert(n3_v1_with_region(world,plan,&budget,&fuel,region_example,&root) == N3_OK);
    n3_v1_finish(world,1);
    n3_v1_region_plan_free(plan);
    n3_v1_begin(world);
    assert(n3_v1_with_row_write(world,root,whole,&called,replace_pair) == N3_OK);
    assert(n3_v1_load_word(world,root,field,&out) == N3_OK && out == 32);
    command(world,"{\"Detach\":[1,7]}");
    command(world,install);
    assert(n3_v1_with_row_write(world,root,whole,&called,replace_pair) == N3_INVALID_LOCATION);
    assert(called == 1);
    assert(n3_v1_load_word(world,root,field,&out) == N3_INVALID_LOCATION && out == 32);
    n3_v1_finish(world,1);
    assert(n3_v1_load_word(world,root,field,&out) == N3_OK && out == 23);
    N3Place *base = n3_v1_place_new(), *leaf = n3_v1_place_new();
    assert(n3_v1_bind_root(world,root,base) == N3_OK);
    assert(n3_v1_project_field(world,base,2,leaf) == N3_OK);
    assert(n3_v1_project_field(world,base,9,leaf) == N3_INVALID_LOCATION);
    assert(n3_v1_place_load(world,leaf,&out) == N3_OK && out == 23);
    command(world,"{\"Declare\":[{\"Resource\":8},{\"base\":{\"Array\":\"Word\"},\"extensions\":[]}]}");
    command(world,"{\"Resource\":[8,{\"Array\":[{\"Word\":41}]}]}");
    N3Root array = {0,0,8,N3_RESOURCE};
    assert(n3_v1_bind_root(world,array,base) == N3_OK);
    assert(n3_v1_project_index(world,base,0,leaf) == N3_OK);
    n3_v1_begin(world);
    assert(n3_v1_place_store(world,leaf,43) == N3_OK);
    command(world,"{\"Edit\":[{\"root\":{\"Resource\":8},\"path\":[]},{\"Erase\":0}]}");
    command(world,"{\"Edit\":[{\"root\":{\"Resource\":8},\"path\":[]},{\"Insert\":[0,{\"Word\":41}]}]}");
    assert(n3_v1_place_load(world,leaf,&out) == N3_INVALID_LOCATION && out == 23);
    assert(n3_v1_place_store(world,leaf,45) == N3_INVALID_LOCATION);
    n3_v1_finish(world,1);
    assert(n3_v1_place_load(world,leaf,&out) == N3_OK && out == 41);
    n3_v1_place_free(leaf); n3_v1_place_free(base);
    n3_v1_field_free(field); n3_v1_field_free(whole); n3_v1_free(world);
}
int main(void){typed();region_scratch_reuse();N3World *world=n3_v1_new();command(world,"{\"Declare\":[{\"Resource\":7},{\"base\":\"Word\",\"extensions\":[]}]}");command(world,"{\"Resource\":[7,{\"Word\":42}]}");N3Root root={0,0,7,N3_RESOURCE};uint64_t *words;n3_v1_begin(world);assert(n3_v1_words(world,root,0,0,&words)==N3_OK);n3_store(words,0,99);n3_v1_finish(world,1);assert(n3_v1_words(world,root,0,0,&words)==N3_OK);assert(n3_load(words,0)==42);N3Bytes sentinel={0,77};char invalid[]="{\"Place\":{\"Component\":[1,2,3]}}";assert(n3_v1_command(world,(const uint8_t*)invalid,strlen(invalid),&sentinel)==N3_INVALID_LOCATION);assert(!sentinel.data && sentinel.len==77);n3_v1_free(world);return 0;}
