#include "n3.h"
#include <assert.h>
#include <stdio.h>

typedef struct { N3Root left, right; int32_t distance; uint32_t fault_op; } Distance;
typedef struct { Distance *result; N3RegionFieldV2 x, y; } DistanceV2;

uint32_t tidegarden_distance(const N3RegionContext *, void *);
uint32_t tidegarden_distance_v2(const N3RegionContextV2 *, void *);
#ifndef N3_DISTANCE_DRIVER_ONLY
/* tidegarden.model::distance；把 production::share 的礁石坐标投影并进同步段。 */
uint32_t tidegarden_distance(const N3RegionContext *context, void *data) {
    Distance *args = data;
    uint64_t left_x, left_y, right_x, right_y;
    if (n3_region_load(context, 0, args->left, &left_x)) { args->fault_op = 0; return N3_INVALID_LOCATION; }
    if (n3_region_load(context, 1, args->left, &left_y)) { args->fault_op = 1; return N3_INVALID_LOCATION; }
    if (n3_region_load(context, 2, args->right, &right_x)) { args->fault_op = 2; return N3_INVALID_LOCATION; }
    if (n3_region_load(context, 3, args->right, &right_y)) { args->fault_op = 3; return N3_INVALID_LOCATION; }
    const int32_t dx = (int32_t)(int16_t)left_x - (int32_t)(int16_t)right_x;
    const int32_t dy = (int32_t)(int16_t)left_y - (int32_t)(int16_t)right_y;
    args->distance = (dx < 0 ? -dx : dx) + (dy < 0 ? -dy : dy);
    return N3_OK;
}

uint32_t tidegarden_distance_v2(const N3RegionContextV2 *context, void *data) {
    DistanceV2 *args = data;
    const N3Root left = args->result->left, right = args->result->right;
    const N3RegionEntityV2 left_slot = n3_region_v2_entity(context, left.born);
    const N3RegionEntityV2 right_slot = n3_region_v2_entity(context, right.born);
    const uint64_t *left_x, *left_y, *right_x, *right_y;
    if (n3_region_v2_read(context, args->x, left_slot, left.install, &left_x))
        return n3_region_v2_fault(context, N3_INVALID_LOCATION, 1, 0);
    if (n3_region_v2_read(context, args->y, left_slot, left.install, &left_y))
        return n3_region_v2_fault(context, N3_INVALID_LOCATION, 1, 1);
    if (n3_region_v2_read(context, args->x, right_slot, right.install, &right_x))
        return n3_region_v2_fault(context, N3_INVALID_LOCATION, 1, 2);
    if (n3_region_v2_read(context, args->y, right_slot, right.install, &right_y))
        return n3_region_v2_fault(context, N3_INVALID_LOCATION, 1, 3);
    const int32_t dx = (int32_t)(int16_t)*left_x - (int32_t)(int16_t)*right_x;
    const int32_t dy = (int32_t)(int16_t)*left_y - (int32_t)(int16_t)*right_y;
    args->result->distance = (dx < 0 ? -dx : dx) + (dy < 0 ? -dy : dy);
    return N3_OK;
}
#endif

#ifndef N3_DISTANCE_ENTRY_ONLY
static void command(N3World *world, const char *json) {
    N3Bytes result;
    assert(n3_v1_command(world, (const uint8_t *)json, strlen(json), &result) == N3_OK);
    n3_v1_bytes_free(result);
}

int main(void) {
    N3World *world = n3_v1_new();
    /* Reef={kind, cell={x,y}, durability}；夹具局部编号不进入真实镜像。 */
    command(world, "{\"Declare\":[{\"Component\":0},{\"base\":{\"Record\":[[0,\"Word\"],[1,{\"Record\":[[2,\"Word\"],[3,\"Word\"]]}],[4,\"Word\"]]},\"extensions\":[]}]}");
    for (unsigned row = 0; row < 64; ++row) command(world, "\"Spawn\"");
    command(world, "{\"Install\":[1,0,{\"Record\":{\"0\":{\"Word\":0},\"1\":{\"Record\":{\"2\":{\"Word\":9},\"3\":{\"Word\":9}}},\"4\":{\"Word\":1}}}]}");
    command(world, "{\"Install\":[64,0,{\"Record\":{\"0\":{\"Word\":0},\"1\":{\"Record\":{\"2\":{\"Word\":10},\"3\":{\"Word\":9}}},\"4\":{\"Word\":1}}}]}");
    Distance distance;
    assert(n3_v1_component(world, 1, 0, &distance.left) == N3_OK);
    assert(n3_v1_component(world, 64, 0, &distance.right) == N3_OK);
    N3FieldSpan *x, *y;
    const uint32_t x_path[] = {1, 2}, y_path[] = {1, 3};
    assert(n3_v1_link_field(world, 0, x_path, 2, &x) == N3_OK);
    assert(n3_v1_link_field(world, 0, y_path, 2, &y) == N3_OK);
    N3RegionPlan *plan = n3_v1_region_plan_new();
    N3RegionPlanV2 *plan_v2 = n3_v2_region_plan_new(world);
    DistanceV2 distance_v2 = { .result = &distance };
    assert(n3_v2_region_link_field(world, plan_v2, N3_COMPONENT, 0, x_path, 2, &distance_v2.x) == N3_OK);
    assert(n3_v2_region_link_field(world, plan_v2, N3_COMPONENT, 0, y_path, 2, &distance_v2.y) == N3_OK);
    N3RegionFaultV2 fault;
    const uint64_t births[] = {1, 64};
    for (size_t index = 0; index < 2; ++index) {
        uint32_t slot;
        assert(n3_v1_entity_slot(world, births[index], &slot) == N3_OK);
        assert(slot / 64 == index);
        n3_v1_region_bind(plan, x, slot / 64);
        n3_v1_region_bind(plan, y, slot / 64);
    }
    /* 该段不发计量事件；原 dist/调用点的 Charge 由调度器照常执行。 */
    uint64_t budget = 100, fuel = 100;
    n3_v1_begin(world);
    assert(n3_v1_with_region(world, plan, &budget, &fuel, tidegarden_distance, &distance) == N3_OK);
    assert(distance.distance == 1 && budget == 100 && fuel == 100);
    distance.distance = -1;
    assert(n3_v2_with_region(world, plan_v2, NULL, &budget, &fuel, &fault, tidegarden_distance_v2, &distance_v2) == N3_OK);
    assert(distance.distance == 1 && budget == 100 && fuel == 100);
    puts("潮庭 distance((9,9), (10,9))：v1 / v2 = 1");
    ++distance.right.install;
    distance.distance = -1;
    assert(n3_v1_with_region(world, plan, &budget, &fuel, tidegarden_distance, &distance) == N3_INVALID_LOCATION);
    assert(distance.distance == -1 && distance.fault_op == 2);
    assert(n3_v2_with_region(world, plan_v2, NULL, &budget, &fuel, &fault, tidegarden_distance_v2, &distance_v2) == N3_REGION_FAULT);
    assert(distance.distance == -1 && fault.kind == N3_INVALID_LOCATION && fault.site == 1 && fault.operation == distance.fault_op);
    ++distance.left.install;
    assert(n3_v1_with_region(world, plan, &budget, &fuel, tidegarden_distance, &distance) == N3_INVALID_LOCATION);
    assert(distance.distance == -1 && distance.fault_op == 0);
    assert(n3_v2_with_region(world, plan_v2, NULL, &budget, &fuel, &fault, tidegarden_distance_v2, &distance_v2) == N3_REGION_FAULT);
    assert(distance.distance == -1 && fault.kind == N3_INVALID_LOCATION && fault.site == 1 && fault.operation == distance.fault_op);
    assert(budget == 100 && fuel == 100);
    n3_v1_finish(world, 1);
    n3_v2_region_plan_free(plan_v2);
    n3_v1_region_plan_free(plan);
    n3_v1_field_free(y);
    n3_v1_field_free(x);
    n3_v1_free(world);
}
#endif
