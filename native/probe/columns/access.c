#include "column.h"

REGION int field_batch(Physical * CONTEXT ctx, const Location *places, size_t count,
                       uint64_t *result, int writing) {
    uint64_t sum = 0;
    for (size_t index = 0; index < count; ++index) {
        Location place = places[index];
        Column *column = &ctx->columns[place.component];
        if (!place.stamp || place.slot >= column->slots || column->stamps[place.slot] != place.stamp)
            return 1;
        size_t addr = place.slot * column->stride + place.offset;
        if (writing) {
            size_t page = addr / PAGE_BYTES;
            if (!(column->dirty[page / 64] & (UINT64_C(1) << (page % 64))))
                snapshot(column, page);
            column->words[addr / 8] = index;
        } else {
            sum += column->words[addr / 8];
        }
    }
    *result = sum;
    return 0;
}
