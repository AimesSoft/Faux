#include "n3.h"

typedef struct {
    N3RegionFieldV2 field;
    uint64_t born[2], install[2], start;
    uint32_t operations[4];
    uint64_t words[2][2];
} PairedRead;

uint32_t n6_paired_read_v2(const N3RegionContextV2 *context, void *data) {
    PairedRead *args = data;
    for (size_t index = 0; index < 2; ++index) {
        const size_t projection = 2 * index;
        const N3RegionEntityV2 entity = n3_region_v2_entity(context, args->born[index]);
        if (n3_region_v2_check_root(context, args->field, entity, args->install[index]))
            return n3_region_v2_fault(context, N3_INVALID_LOCATION,
                args->start + projection, args->operations[projection]);
        const uint64_t *words;
        if (n3_region_v2_read(context, args->field, entity, args->install[index], &words))
            return n3_region_v2_fault(context, N3_INVALID_LOCATION,
                args->start + projection + 1, args->operations[projection + 1]);
        args->words[index][0] = words[0];
        args->words[index][1] = words[1];
    }
    return N3_OK;
}
