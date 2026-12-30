#pragma STDC FP_CONTRACT OFF
#include "n3.h"
#if defined(__clang__) && !__STDC_HOSTED__
/* 跨目标发射对象时可仅用 Clang 自带的头文件。最终链接仍须提供目标运行库。 */
#define memcpy __builtin_memcpy
#define memmove __builtin_memmove
#define memset __builtin_memset
#define fabs __builtin_fabs
#define fmod __builtin_fmod
#define isnan __builtin_isnan
#define round __builtin_round
#define trunc __builtin_trunc
#else
#include <math.h>
#endif

#if defined(_WIN32)
#define N6_EXPORT __declspec(dllexport)
#else
#define N6_EXPORT
#endif

/* 帧内动态数组的字缓冲：不在世界里，由宿主持有并在扩容回调里换地址；
   len、cap 以元素计。扩容回调之后从本次调用的描述符重取。 */
typedef struct { uint64_t *words; size_t len, cap; } N6Buffer;

/* 数组值：一个字，指向帧内堆或会话常量里的数组头，0 是空数组。值语义靠写时复制：shared 置位
   表示这个头可能有不止一个持有者，写入前先换成自己的一份。
   元素位置记下标和投影时的 epoch；born 是本值写进当前位置时的代数，写时复制不改它们。
   结构修改在下标 k 处发生时，k 及其后的旧位置失效：low 是历来最小的 k，since 是 base 之后最小的 k。 */
typedef struct {
    uint64_t *words;
    size_t len, cap, low, since;
    uint64_t epoch, born, base;
    uint64_t shared;
} N6Array;

/* 帧内数组的堆：只增不减，由宿主在这次进入结束时整体归还，无数组结果的函数在返回时归还自己的部分。
   grow 换到至少还有 need 个字的下一块；它不碰世界。 */
typedef struct N6Heap N6Heap;
struct N6Heap {
    uint64_t *cur, *end;
    uint64_t epoch;
    size_t chunk;
    void (*grow)(N6Heap *, size_t need);
    /* 世界可能有结构变化时由宿主加一。 */
    uint64_t version;
};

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
    /* 嵌套数组元素里各平铺位置的格偏移。 */
    const size_t *spans;
    /* 本入口各调用目标的入口槽，按入口降级时登记调用目标的顺序。 */
    const N6Slot *slots;
    /* 展开时留了检查的各个被调者：0 表示没被模组改过，走展开的代码；否则是解释函数表下标加一。 */
    const uint64_t *guards;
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
    N6Heap *heap;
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

/* 嵌套数组的一页地址，与 `run.rs` 的 `NestedView` 同形；键另存，依次是根的出生号、安装号和沿途各层见证。
   宿主没有可能改动世界结构的操作时（heap->version 未变）一直有效：直接写只落在已登记撤销、已独占的页上。 */
typedef struct {
    uint64_t *words;
    const uint64_t *stamps;
    size_t count, len, width;
    uint64_t epoch;
    size_t number;
    uint64_t version;
    uint32_t writable;
} N6Page;

/* 取得数组的第 number 页。命中时不离开生成代码；marks 是沿途 depth 层的见证，每层三个字。 */
static inline uint32_t n6_page(const N3RegionContextV2 *ctx, const N6Call *call, const N6Entry *entry, N6Page *page, uint64_t *key,
    size_t path, uint64_t born, uint64_t install, const uint64_t *marks, size_t depth, size_t number, uint32_t write) {
    int hit = page->version == call->heap->version && page->number == number && page->writable >= write && key[0] == born && key[1] == install;
    for (size_t i = 0; i < 3 * depth; ++i) hit = hit && key[2 + i] == marks[i];
    if (__builtin_expect(hit, 1)) return N3_OK;
    page->version = 0;
    N6Operands operands = {entry->id, path, born, install, (uint64_t)(uintptr_t)marks, number, (uint64_t *)page, NULL};
    const uint32_t status = n3_region_v2_host(ctx, write ? 33 : 32, &operands);
    if (status) return status;
    page->number = number;
    page->writable = write;
    page->version = call->heap->version;
    key[0] = born;
    key[1] = install;
    for (size_t i = 0; i < 3 * depth; ++i) key[2 + i] = marks[i];
    return N3_OK;
}

/* 记下第 at 个元素的见证；调用方已查过界并取得它所在的页。 */
static inline void n6_mark(const N6Page *page, uint64_t *mark, uint64_t at) {
    mark[0] = at;
    mark[1] = page->epoch;
    mark[2] = page->stamps[at % 64];
}

/* 最内层一组见证指的元素的首格；元素已不在原处时位置失效。 */
static inline uint32_t n6_element(const N3RegionContextV2 *ctx, const N6Call *call, const N6Entry *entry, N6Page *page, uint64_t *key,
    size_t path, uint64_t born, uint64_t install, const uint64_t *marks, size_t depth, uint32_t write, uint64_t **row) {
    const uint64_t *mark = marks + 3 * (depth - 1);
    const uint32_t status = n6_page(ctx, call, entry, page, key, path, born, install, marks, depth - 1, mark[0] / 64, write);
    if (status) return status;
    const size_t at = mark[0] % 64;
    if (at >= page->count || page->epoch != mark[1] || page->stamps[at] != mark[2]) return N3_INVALID_LOCATION;
    *row = page->words + at * page->width;
    return N3_OK;
}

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

static const N6Array n6_no_items = {0};

static inline const N6Array *n6_items(uint64_t handle) {
    return handle ? (const N6Array *)(uintptr_t)handle : &n6_no_items;
}

static __attribute__((unused)) N6Array *n6_new_array(N6Heap *heap, size_t cap, size_t stride) {
    const size_t head = sizeof(N6Array) / sizeof(uint64_t), need = head + cap * stride;
    if ((size_t)(heap->end - heap->cur) < need) heap->grow(heap, need);
    N6Array *array = (N6Array *)(void *)heap->cur;
    array->words = heap->cur + head;
    heap->cur += need;
    array->len = 0;
    array->cap = cap;
    array->low = array->since = SIZE_MAX;
    array->epoch = array->born = array->base = ++heap->epoch;
    array->shared = 0;
    return array;
}

static __attribute__((noinline, unused)) N6Array *n6_own_slow(N6Heap *heap, uint64_t *holder, size_t stride, size_t extra) {
    N6Array *old = (N6Array *)(uintptr_t)*holder;
    const size_t len = old ? old->len : 0, need = len + extra;
    size_t cap = extra ? (len * 2 > need ? len * 2 : need) : need;
    if (extra && cap < 4) cap = 4;
    if (old && !old->shared) {
        /* 正好在堆顶的数组就地加长。 */
        const size_t more = (cap - old->cap) * stride;
        if (old->words + old->cap * stride == heap->cur && (size_t)(heap->end - heap->cur) >= more) {
            heap->cur += more;
            old->cap = cap;
            return old;
        }
    }
    N6Array *array = n6_new_array(heap, cap, stride);
    if (old) {
        if (len) memcpy(array->words, old->words, len * stride * sizeof(uint64_t));
        array->len = len;
        array->low = old->low;
        array->since = old->since;
        array->epoch = old->epoch;
        array->born = old->born;
        array->base = old->base;
    }
    *holder = (uint64_t)(uintptr_t)array;
    return array;
}

/* 取得可写的数组头，并保证还放得下 extra 个元素。 */
static inline N6Array *n6_own(N6Heap *heap, uint64_t *holder, size_t stride, size_t extra) {
    N6Array *array = (N6Array *)(uintptr_t)*holder;
    if (!array || array->shared || array->cap < array->len + extra) return n6_own_slow(heap, holder, stride, extra);
    return array;
}

static inline int n6_borrowed(uint64_t handle) {
    return handle && ((const N6Array *)(uintptr_t)handle)->shared;
}

static inline void n6_share(uint64_t handle) {
    N6Array *array = (N6Array *)(uintptr_t)handle;
    if (array && !array->shared) array->shared = 1;
}

/* 整体写进一个位置的数组值得到新代数，位置里原有元素的旧投影全部失效。 */
static __attribute__((unused)) uint64_t n6_renew(N6Heap *heap, uint64_t handle) {
    N6Array *array = (N6Array *)(uintptr_t)handle;
    if (!array) return 0;
    if (array->shared) {
        N6Array *head = n6_new_array(heap, 0, 0);
        head->words = array->words;
        head->len = array->len;
        head->cap = array->cap;
        head->shared = 1;
        return (uint64_t)(uintptr_t)head;
    }
    array->epoch = array->born = array->base = ++heap->epoch;
    array->low = array->since = SIZE_MAX;
    return handle;
}

/* 投影一个元素：记下当前代数，此后的结构修改与更早的分开计。 */
static inline uint64_t n6_project(const N6Array *items) {
    N6Array *array = (N6Array *)(uintptr_t)items;
    if (array->base != array->epoch) {
        array->base = array->epoch;
        array->since = SIZE_MAX;
    }
    return array->epoch;
}

static inline int n6_item_valid(const N6Array *array, uint64_t at, uint64_t epoch) {
    if (at >= array->len) return 0;
    if (array->epoch == epoch) return 1;
    return epoch >= array->born && at < (epoch >= array->base ? array->since : array->low);
}

/* 下标 at 及其后的旧元素位置失效。 */
static inline void n6_shift(N6Heap *heap, N6Array *array, size_t at) {
    array->epoch = ++heap->epoch;
    if (at < array->low) array->low = at;
    if (at < array->since) array->since = at;
}

/* 把资源数组整份读成数组值；父位置失效时不写输出。 */
static __attribute__((unused)) uint32_t n6_load_array(const N3RegionContextV2 *ctx, N6Heap *heap, N3RegionArrayV2 source, uint64_t *out) {
    size_t len;
    if (n3_region_v2_array_len(ctx, source, &len)) return N3_INVALID_LOCATION;
    if (!len) { *out = 0; return N3_OK; }
    N6Array *array = n6_new_array(heap, len, source.width);
    const N3RegionArrayPageV2 *pages = ctx->arrays[source.index].pages;
    const size_t stride = source.width;
    for (size_t at = 0; stride && at < len; at += 64)
        memcpy(array->words + at * stride, pages[at / 64].values, (len - at < 64 ? len - at : 64) * stride * sizeof(uint64_t));
    array->len = len;
    *out = (uint64_t)(uintptr_t)array;
    return N3_OK;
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
