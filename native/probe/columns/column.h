#include <stddef.h>
#include <stdint.h>

enum { PAGE_BYTES = 4096 };
typedef struct {
    uint64_t *words, *stamps, *dirty, *saved;
    size_t stride, slots;
} Column;
typedef struct { Column *columns; uint64_t budget, fuel; } Physical;
typedef struct { uint32_t component, slot; uint64_t stamp; uint32_t offset; } Location;
_Static_assert(sizeof(Column) == 48 && offsetof(Column, stride) == 32, "列描述符布局不同");
_Static_assert(sizeof(Location) == 24 && offsetof(Location, offset) == 16, "逻辑位置布局不同");
#define REGION __attribute__((swiftcall,noinline))
#define CONTEXT __attribute__((swift_context))
void snapshot(Column *column, size_t page);
void finish(Column *column, int rollback);
REGION int field_batch(Physical * CONTEXT ctx, const Location *places, size_t count,
                       uint64_t *result, int writing);
