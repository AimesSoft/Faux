#pragma STDC FP_CONTRACT OFF
#include "n3.h"
#include <math.h>

#if defined(_WIN32)
#define N6_EXPORT __declspec(dllexport)
#else
#define N6_EXPORT
#endif

/* 入口数据只引用宿主装载时签发的句柄和调用方缓冲；births 是会话的逻辑出生号表，
   区域内的实体字一律是逻辑出生号，只在触及运行时行时换成物理行号。 */
/* 帧内动态数组的字缓冲：不在世界里，由宿主持有并在扩容回调里换地址；
   len、cap 以元素计。扩容回调之后从 entry 重取。 */
typedef struct { uint64_t *words; size_t len, cap; } N6Buffer;

typedef struct {
    const N3RegionFieldV2 *fields;
    const N3RegionSumV2 *sums;
    const size_t *components;
    const N3RegionArrayV2 *arrays;
    const uint64_t *births;
    size_t births_len;
    const uint64_t *params;
    uint64_t *result;
    N6Buffer *buffers;
    /* 本帧事件：按事件布局平铺的字，`inputs_item` 是单个事件的字宽。宿主在进入入口前放好。 */
    const uint64_t *inputs;
    size_t inputs_len, inputs_item;
    /* 读表版的常量、字面量与冻结表：装载时按会话程序填好，帧内只读。 */
    const uint64_t *const *tables;
    uint32_t metered;
} N6Entry;

typedef struct {
    size_t index;
    uint64_t born, install, key, value;
    uint64_t *output;
    const uint64_t *input;
} N6Operands;

enum { N6_OVERFLOW = 16, N6_DIVIDE_ZERO, N6_ABANDONED, N6_FUEL, N6_OUT_OF_BOUNDS, N6_OVERLAPPING, N6_HOST_ERROR };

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
    if ((force) || entry->metered) { \
        if (!*ctx->fuel) return n3_region_v2_fault(ctx, N6_FUEL, site, ordinal); \
        --*ctx->fuel; \
    } \
} while (0)

#define N6_HOST(op, index, born, install, key, value, out, site, ordinal) do { \
    N6Operands operands = {index, born, install, key, value, out, NULL}; \
    N6_STATUS(n3_region_v2_host(ctx, op, &operands), site, ordinal); \
} while (0)

#define N6_HOST_IN(op, index, born, install, key, value, out, in, site, ordinal) do { \
    N6Operands operands = {index, born, install, key, value, out, in}; \
    N6_STATUS(n3_region_v2_host(ctx, op, &operands), site, ordinal); \
} while (0)

/* 保证缓冲至少容纳 need 个元素；不够时经宿主扩容。 */
#define N6_RESERVE(buffer, need, site, ordinal) do { \
    if (entry->buffers[buffer].cap < (need)) N6_HOST(10, buffer, 0, 0, 0, need, NULL, site, ordinal); \
} while (0)

/* 值语义的整份复制：目标长度和内容都换成源的。 */
#define N6_COPY_BUFFER(target, source, width, site, ordinal) do { \
    N6_RESERVE(target, entry->buffers[source].len, site, ordinal); \
    if (entry->buffers[source].len) memmove(entry->buffers[target].words, entry->buffers[source].words, \
        entry->buffers[source].len * (width) * sizeof(uint64_t)); \
    entry->buffers[target].len = entry->buffers[source].len; \
} while (0)

/* 推进当前活动查询，返回物理行号；耗尽返回 0。 */
static inline uint64_t n6_advance(const N3RegionContextV2 *ctx) {
    uint64_t page;
    N3RegionRowV2 row;
    while (n3_region_v2_query_page(ctx, &page) == N3_OK) {
        if (n3_region_v2_query_row(ctx, page, &row) == N3_OK) return row.entity.born;
    }
    return 0;
}

static inline uint64_t n6_logical(const N6Entry *entry, uint64_t row) {
    const size_t len = entry->births_len;
    if (!len) return row;
    if (row <= len) return entry->births[row - 1];
    return entry->births[len - 1] + (row - len);
}

/* 逻辑出生号换物理行号；会话里从未出现过的出生号得 0，按死实体处理。 */
static inline uint64_t n6_row(const N6Entry *entry, uint64_t born) {
    const size_t len = entry->births_len;
    if (!len) return born;
    const uint64_t last = entry->births[len - 1];
    if (born > last) return born - last + len;
    size_t low = 0, high = len;
    while (low < high) {
        const size_t middle = low + (high - low) / 2;
        if (entry->births[middle] < born) low = middle + 1; else high = middle;
    }
    return entry->births[low] == born ? low + 1 : 0;
}

/* 与 exec 的 Number::sin_turns 逐位一致：四分之一周期内的七项泰勒展开。 */
static inline uint64_t n6_sin_turns(uint64_t turns) {
    const uint64_t fraction = turns & UINT64_C(0xffffffff);
    const uint64_t quadrant = fraction >> 30;
    __int128 within = (__int128)(fraction & UINT64_C(0x3fffffff));
    if (quadrant % 2 == 1) within = ((__int128)1 << 30) - within;
    const __int128 angle = (within * INT64_C(6746518852)) >> 30;
    const __int128 square = (angle * angle) >> 32;
    __int128 term = angle, sum = angle;
    static const int divisors[5] = {6, 20, 42, 72, 110};
    for (int index = 0; index < 5; ++index) {
        term = -((term * square) >> 32) / divisors[index];
        sum += term;
    }
    return (uint64_t)(int64_t)(quadrant >= 2 ? -sum : sum);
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
