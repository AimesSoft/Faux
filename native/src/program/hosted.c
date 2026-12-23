#pragma STDC FP_CONTRACT OFF
#include "n3.h"
#include <math.h>

#if defined(_WIN32)
#define N6_EXPORT __declspec(dllexport)
#else
#define N6_EXPORT
#endif

/* 帧内动态数组的字缓冲：不在世界里，由宿主持有并在扩容回调里换地址；
   len、cap 以元素计。扩容回调之后从本次调用的描述符重取。 */
typedef struct { uint64_t *words; size_t len, cap; } N6Buffer;

typedef struct N6Entry N6Entry;

/* 会话入口槽：区域内未内联的调用经它进入被调者，调用者的代码里没有被调者的符号。
   装载时按会话的选版结果填：被调者选中的区域入口代码与它的描述符。 */
typedef struct { N3RegionEntryV2 code; const N6Entry *entry; } N6Slot;

/* 入口号定位宿主描述符；列和数组句柄由同一会话计划签发。 */
struct N6Entry {
    size_t id;
    const N3RegionFieldV2 *fields;
    const N3RegionSumV2 *sums;
    const size_t *components;
    const N3RegionArrayV2 *arrays;
    /* 读表版的常量、字面量与冻结表由会话装载时填好。 */
    const uint64_t *const *tables;
    /* 本入口各调用目标的入口槽，按入口降级时登记调用目标的顺序。 */
    const N6Slot *slots;
    size_t buffer_count, input_item;
    /* 本入口会打开区域查询：调用它前后由宿主换下、换回调用者的活动游标。 */
    uint32_t queries;
    /* 动态句柄从这一编号开始，内容与会话静态表不相交。 */
    size_t literal_count;
};

/* 调用方为这次进入提供参数、结果、计量标志和缓冲。区域内的实体字是逻辑出生号，
   只在触及运行时行时换成物理行号。 */
typedef struct {
    const N6Entry *entry;
    const uint64_t *births;
    size_t births_len;
    const uint64_t *params;
    uint64_t *result;
    N6Buffer *buffers;
    /* 本帧事件：按事件布局平铺的字，`inputs_item` 是单个事件的字宽。宿主在进入入口前放好。 */
    const uint64_t *inputs;
    size_t inputs_len, inputs_item;
    uint32_t metered;
    /* 区域内调用的深度：段根为 0，每经一次入口槽加一。同一深度同时只有一个活动的调用，
       宿主按（深度，缓冲号）给帧内缓冲分配存储，兄弟调用复用，嵌套调用互不覆盖。 */
    size_t depth;
} N6Call;

/* 优化形的非标量块参数；标量仍直接使用 uint64_t。 */
enum {
    N6_PHI_WORDS = 1, N6_PHI_WORLD, N6_PHI_TABLE, N6_PHI_CURSOR, N6_PHI_FROZEN,
    N6_PHI_ELEMENT, N6_PHI_BUFFER, N6_PHI_BUFFER_ELEMENT, N6_PHI_TABLE_REF,
    N6_PHI_FROZEN_REF, N6_PHI_INPUT, N6_PHI_KEY, N6_PHI_ARRAY_CURSOR,
    N6_KIND_LOCAL, N6_KIND_RESOURCE, N6_KIND_COMPONENT,
};

typedef struct {
    uint32_t kind, path_len, whole;
    uint64_t words, alive, a, b, c, meta;
    uint32_t path[64];
    N3RegionElementV2 element;
} N6Phi;

typedef struct {
    size_t entry, index;
    uint64_t born, install, key, value;
    uint64_t *output;
    const uint64_t *input;
} N6Operands;

enum { N6_OVERFLOW = 16, N6_DIVIDE_ZERO, N6_ABANDONED, N6_FUEL, N6_OUT_OF_BOUNDS, N6_OVERLAPPING, N6_HOST_ERROR,
    N6_ASSUME_FAILED };

/* 断言陷阱：只出现在带陷阱降级出的区域代码里。条件是中端已证明的性质，不成立说明证明或发射有错；
   位点栏放本文件的行号，供定位。 */
#define N6_ASSUME(expr) do { \
    if (!(expr)) return n3_region_v2_fault(ctx, N6_ASSUME_FAILED, __LINE__, 0); \
} while (0)

#define N6_STATUS(expr, site, ordinal) do { \
    uint32_t status = (expr); \
    if (status == N3_REGION_FAULT) return status; \
    if (status) return n3_region_v2_fault(ctx, status, site, ordinal); \
} while (0)

#define N6_CHECK(expr, site, ordinal) do { \
    uint32_t slot_index; \
    if (!(expr)) return n3_region_v2_fault(ctx, N3_INVALID_LOCATION, site, ordinal); \
} while (0)

#define N6_CHARGE(site, ordinal, force) do { \
    if (!*ctx->budget) return n3_region_v2_fault(ctx, N6_ABANDONED, site, ordinal); \
    --*ctx->budget; \
    if ((force) || call->metered) { \
        if (!*ctx->fuel) return n3_region_v2_fault(ctx, N6_FUEL, site, ordinal); \
        --*ctx->fuel; \
    } \
} while (0)

#define N6_HOST(op, index, born, install, key, value, out, site, ordinal) do { \
    N6Operands operands = {entry->id, index, born, install, key, value, out, NULL}; \
    N6_STATUS(n3_region_v2_host(ctx, op, &operands), site, ordinal); \
} while (0)

#define N6_HOST_IN(op, index, born, install, key, value, out, in, site, ordinal) do { \
    N6Operands operands = {entry->id, index, born, install, key, value, out, in}; \
    N6_STATUS(n3_region_v2_host(ctx, op, &operands), site, ordinal); \
} while (0)

/* 保证缓冲至少容纳 need 个元素；不够时经宿主扩容。 */
#define N6_RESERVE(buffer, need, site, ordinal) do { \
    if (call->buffers[buffer].cap < (need)) N6_HOST(10, buffer, 0, 0, call->depth, need, (uint64_t *)(call->buffers + (buffer)), site, ordinal); \
} while (0)

/* 值语义的整份复制：目标长度和内容都换成源的。 */
#define N6_COPY_BUFFER(target, source, width, site, ordinal) do { \
    N6_RESERVE(target, call->buffers[source].len, site, ordinal); \
    if (call->buffers[source].len) memmove(call->buffers[target].words, call->buffers[source].words, \
        call->buffers[source].len * (width) * sizeof(uint64_t)); \
    call->buffers[target].len = call->buffers[source].len; \
} while (0)

#ifdef N3_DESCRIPTOR_COUNT
uint64_t n3_descriptor_loads;
#endif

/* 物理化的地址值：某列里一个根所在页的描述符（资源的根恒在槽 0），连同列号、步长、槽号和
   解析时实体是否存活。只在两次回调之间有效：回调后整份重取，写屏障慢路径返回后就地重取。 */
typedef struct { const N3RegionPageV2 *page; size_t column, stride; uint32_t slot, live; } N6PageRef;
/* 资源数组的地址值：父记录页（行 0）与数组视图。生命期同上。 */
typedef struct { const N3RegionPageV2 *parent; const N3RegionArrayViewV2 *view; } N6ArrayRef;

/* 与 n3_region_v2_entity、n3_region_v2_live、n3_region_v2_page 合起来同义，只取一次列描述符。 */
static inline N6PageRef n6_page_ref(const N3RegionContextV2 *ctx, size_t column, uint64_t born, int resource) {
    N6PageRef ref = {NULL, column, 0, 0, 1};
    if (!resource) {
        const N3RegionEntityV2 entity = n3_region_v2_entity(ctx, born);
        ref.slot = entity.slot;
        ref.live = (uint32_t)n3_region_v2_live(ctx, entity);
    }
    if (column != SIZE_MAX) {
        const N3RegionColumnV2 *view = ctx->columns + column;
        N3_DESCRIPTOR_LOAD();
        const size_t number = ref.slot / 64;
        ref.stride = view->stride;
        if (number < view->count && view->pages[number].stamps) ref.page = view->pages + number;
    }
    return ref;
}

/* 与 n3_region_v2_check_root 同义：资源看根行已初始化，组件看实体存活且安装号未变。 */
static inline int n6_root_valid(const N6PageRef *root, int resource, uint64_t install) {
    if (resource) return root->page && root->page->stamps[0] != 0;
    return install && root->live && root->page && root->page->stamps[root->slot % 64] == install;
}

/* 与 n3_region_v2_component 同义。 */
static inline uint64_t n6_root_stamp(const N6PageRef *root) {
    return root->live && root->page ? root->page->stamps[root->slot % 64] : 0;
}

/* 字段所在列里根所在的页及该列步长；与根同列时就是地址值里的页。 */
static inline const N3RegionPageV2 *n6_column_page(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    const N6PageRef *root, size_t *stride) {
    if (field.column == root->column) { *stride = root->stride; return root->page; }
    const N3RegionPageV2 *page = n3_region_v2_page(ctx, field.column, root->slot);
    if (page) { N3_DESCRIPTOR_LOAD(); *stride = ctx->columns[field.column].stride; }
    return page;
}

/* 与 n3_region_v2_checked 同义：在原位点复验安装号，页取自地址值。 */
static inline const N3RegionPageV2 *n6_field_page(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    const N6PageRef *root, uint64_t install, size_t *stride) {
    if ((field.kind & ~N3_REGION_READ_ONLY) == N3_RESOURCE) install = 1;
    else if (!install || !root->live) return NULL;
    const N3RegionPageV2 *page = n6_column_page(ctx, field, root, stride);
    return page && page->stamps[root->slot % 64] == install ? page : NULL;
}

/* 字段位置此刻是否有效；只供断言陷阱复验。 */
static inline int n6_field_valid(const N3RegionContextV2 *ctx, N3RegionFieldV2 field, const N6PageRef *root, uint64_t install) {
    size_t stride;
    return n6_field_page(ctx, field, root, install, &stride) != NULL;
}

/* 与 n3_region_v2_address 同义，步长取自地址值。 */
static inline uint64_t *n6_address(N3RegionFieldV2 field, const N3RegionPageV2 *page, uint32_t row, size_t stride) {
    if (!field.width) return NULL;
    uint64_t *base = page->rows ? page->rows[row] : page->words + row * stride;
    return base + field.offset;
}

static inline N6ArrayRef n6_array_ref(const N3RegionContextV2 *ctx, N3RegionArrayV2 array) {
    N6ArrayRef ref = {n3_region_v2_page(ctx, array.column, 0), ctx->arrays + array.index};
    N3_DESCRIPTOR_LOAD();
    return ref;
}

/* 与 n3_region_v2_check_array_parent 同义。 */
static inline int n6_array_parent(const N6ArrayRef *ref) {
    return ref->parent && ref->parent->stamps[0] == 1;
}

/* 与 n3_region_v2_check_array_element 同义。 */
static inline int n6_element_valid(const N6ArrayRef *ref, N3RegionElementV2 element) {
    const N3RegionArrayViewV2 *view = ref->view;
    return n6_array_parent(ref) && element.epoch == view->epoch && element.index < *view->len
        && view->pages[element.index / 64].stamps[element.index % 64] == element.stamp;
}

/* 写屏障慢路径。返回后全部地址值都可能已失效，调用方必须重取还会用到的每一个。 */
static inline uint32_t n6_backup_page(const N3RegionContextV2 *ctx, size_t column, size_t number) {
    return ctx->callbacks->backup(ctx, column, number);
}

static inline uint32_t n6_backup_array(const N3RegionContextV2 *ctx, size_t array, size_t number) {
    return ctx->callbacks->array_backup(ctx, array, number);
}

/* 追加慢路径，同上。 */
static inline uint32_t n6_push_array(const N3RegionContextV2 *ctx, size_t array, const uint64_t *item) {
    return ctx->callbacks->array_push(ctx, array, item);
}

/* 推进当前活动查询，返回物理行号；耗尽返回 0。 */
static inline uint64_t n6_advance(const N3RegionContextV2 *ctx) {
    uint64_t page;
    N3RegionRowV2 row;
    while (n3_region_v2_query_page(ctx, &page) == N3_OK) {
        if (n3_region_v2_query_row(ctx, page, &row) == N3_OK) return row.entity.born;
    }
    return 0;
}

static inline uint64_t n6_logical(const N6Call *call, uint64_t row) {
    const size_t len = call->births_len;
    if (!len) return row;
    if (row <= len) return call->births[row - 1];
    return call->births[len - 1] + (row - len);
}

/* 逻辑出生号换物理行号；会话里从未出现过的出生号得 0，按死实体处理。 */
static inline uint64_t n6_row(const N6Call *call, uint64_t born) {
    const size_t len = call->births_len;
    if (!len) return born;
    const uint64_t last = call->births[len - 1];
    if (born > last) return born - last + len;
    size_t low = 0, high = len;
    while (low < high) {
        const size_t middle = low + (high - low) / 2;
        if (call->births[middle] < born) low = middle + 1; else high = middle;
    }
    return call->births[low] == born ? low + 1 : 0;
}

/* 按参考实现逐项算绝对值，保留每次舍入：负项乘平方后算术右移向下取整，
   所以从负项算下一项要把乘积向上取整，再作向零截断的整数除法。 */
static inline __attribute__((always_inline)) uint64_t n6_sin_turns(uint64_t turns) {
    uint64_t within = turns & UINT64_C(0x3fffffff);
    if (turns & (UINT64_C(1) << 30)) within = (UINT64_C(1) << 30) - within;
    const uint64_t x = (within * UINT64_C(6746518852)) >> 30;
    const uint64_t square = ((unsigned __int128)x * x) >> 32;
    const uint64_t t3 = (uint64_t)(((unsigned __int128)x * square) >> 32) / 6;
    const uint64_t t5 = (uint64_t)(((unsigned __int128)t3 * square + UINT32_MAX) >> 32) / 20;
    /* 代入 x 上界可得 square < 2^34、t3 < 2^32、t5 < 2^29。
       其后各项递减，乘积加舍入量也放得下 64 位。 */
    const uint64_t t7 = ((t5 * square) >> 32) / 42;
    const uint64_t t9 = ((t7 * square + UINT32_MAX) >> 32) / 72;
    const uint64_t t11 = ((t9 * square) >> 32) / 110;
    const uint64_t sum = x - t3 + t5 - t7 + t9 - t11;
    return (turns & (UINT64_C(1) << 31)) ? -sum : sum;
}

/* 零 UB 浮点位转换与精确排序/饱和转换，与 exec/src/number.rs 逐位一致。 */
static inline float n6_u64_to_f32(uint64_t bits) {
    uint32_t low = (uint32_t)bits;
    float value;
    memcpy(&value, &low, sizeof(value));
    return value;
}

static inline uint64_t n6_f32_to_u64(float value) {
    uint32_t bits;
    memcpy(&bits, &value, sizeof(bits));
    return (uint64_t)bits;
}

static inline double n6_u64_to_f64(uint64_t bits) {
    double value;
    memcpy(&value, &bits, sizeof(value));
    return value;
}

static inline uint64_t n6_f64_to_u64(double value) {
    uint64_t bits;
    memcpy(&bits, &value, sizeof(bits));
    return bits;
}

static inline double n6_f32_to_f64(uint64_t bits) {
    return (double)n6_u64_to_f32(bits);
}

static inline uint64_t n6_f64_to_f32_u64(double value) {
    return n6_f32_to_u64((float)value);
}

static inline int n6_eq(uint64_t a, uint64_t b) {
    return a == b;
}

static inline int64_t n6_f64_order_key(uint64_t bits) {
    return (int64_t)(bits ^ ((uint64_t)((int64_t)bits >> 63) >> 1));
}

static inline int64_t n6_f64_to_i64_sat(double d) {
    if (isnan(d)) return 0;
    if (d >= 9223372036854775808.0) return INT64_MAX;
    if (d <= -9223372036854775808.0) return INT64_MIN;
    return (int64_t)d;
}

static inline __int128 n6_f64_to_i128_sat(double d) {
    const __int128 i128_max = (__int128)((~(unsigned __int128)0) >> 1);
    const __int128 i128_min = -i128_max - 1;
    if (isnan(d)) return 0;
    if (d >= 170141183460469231731687303715884105728.0) return i128_max;
    if (d <= -170141183460469231731687303715884105728.0) return i128_min;
    return (__int128)d;
}
