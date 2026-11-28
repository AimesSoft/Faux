#include "column.h"
#include <string.h>

void snapshot(Column *column, size_t page) {
    size_t start = page * (PAGE_BYTES / 8);
    memcpy(column->saved + start, column->words + start, PAGE_BYTES);
    column->dirty[page / 64] |= UINT64_C(1) << (page % 64);
}

void finish(Column *column, int rollback) {
    size_t pages = (column->slots * column->stride + PAGE_BYTES - 1) / PAGE_BYTES;
    for (size_t page = 0; page < pages; ++page) {
        uint64_t bit = UINT64_C(1) << (page % 64);
        if (!(column->dirty[page / 64] & bit)) continue;
        size_t start = page * (PAGE_BYTES / 8);
        if (rollback) memcpy(column->words + start, column->saved + start, PAGE_BYTES);
        column->dirty[page / 64] &= ~bit;
    }
}
