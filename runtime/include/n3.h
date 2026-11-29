#ifndef FAUX_N3_V1_H
#define FAUX_N3_V1_H
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct N3World N3World;
typedef struct N3Reference N3Reference;
typedef struct N3Query N3Query;
typedef struct N3Cursor N3Cursor;
typedef struct N3Snapshot N3Snapshot;
uint32_t n3_v1_snapshot(const N3World *,const uint8_t *place,size_t,N3Snapshot **);
uint32_t n3_v1_assign(N3World *, const uint8_t *place,size_t,const N3Snapshot *);
void n3_v1_snapshot_free(N3Snapshot *);
typedef struct { uint8_t *data; size_t len; } N3Bytes;
typedef struct { uint64_t born, install; uint32_t id, kind; } N3Root;
enum { N3_LOCAL, N3_RESOURCE, N3_COMPONENT };
typedef struct N3FrameSchema N3FrameSchema;
typedef struct N3FieldSpan N3FieldSpan;
typedef struct N3Place N3Place;
N3Place *n3_v1_place_new(void);
void n3_v1_place_free(N3Place *);
uint32_t n3_v1_bind_root(const N3World *,N3Root,N3Place *);
uint32_t n3_v1_project_field(const N3World *,const N3Place *,uint32_t,N3Place *);
uint32_t n3_v1_project_case(const N3World *,const N3Place *,uint32_t,N3Place *);
uint32_t n3_v1_project_index(const N3World *,const N3Place *,int32_t,N3Place *);
uint32_t n3_v1_project_key_i32(const N3World *,const N3Place *,int32_t,N3Place *);
uint32_t n3_v1_place_load(const N3World *,const N3Place *,uint64_t *);
uint32_t n3_v1_place_store(N3World *,const N3Place *,uint64_t);
typedef struct { uint64_t activation, stamp; uint32_t slot, offset; } N3FramePlace;
N3FrameSchema *n3_v1_frame_schema(const uint32_t *,size_t);
void n3_v1_frame_schema_free(N3FrameSchema *);
uint64_t n3_v1_frame_open(N3World *,const N3FrameSchema *);
uint32_t n3_v1_frame_init(N3World *,uint64_t,uint32_t,const uint64_t *,size_t,N3FramePlace *);
uint32_t n3_v1_frame_load(const N3World *,N3FramePlace,uint64_t *);
uint32_t n3_v1_frame_store(N3World *,N3FramePlace,uint64_t);
uint32_t n3_v1_frame_close(N3World *,uint64_t);
uint32_t n3_v1_component(const N3World *,uint64_t,uint32_t,N3Root *);
uint32_t n3_v1_link_field(const N3World *,uint32_t,const uint32_t *,size_t,N3FieldSpan **);
void n3_v1_field_free(N3FieldSpan *);
uint32_t n3_v1_load_word(const N3World *,N3Root,const N3FieldSpan *,uint64_t *);
uint32_t n3_v1_store_word(N3World *,N3Root,const N3FieldSpan *,uint64_t);
uint32_t n3_v1_with_row_read(const N3World *,N3Root,const N3FieldSpan *,void *,void (*)(void *,const uint64_t *,size_t));
uint32_t n3_v1_with_row_write(N3World *,N3Root,const N3FieldSpan *,void *,void (*)(void *,uint64_t *,size_t));
enum { N3_OK, N3_INVALID_LOCATION, N3_ALREADY_INSTALLED, N3_RESUME_MISMATCH, N3_INVALID_JSON, N3_END };
/* 区域 ABI v1：页固定 64 行；字段按入口绑定顺序编号。所有地址只在回调内有效。
   同一页的绑定共用一个脏位；仅通过内联函数写字槽，不直接修改描述符和见证。 */
typedef struct { const uint64_t *stamps; uint64_t *words, *before; size_t stride; } N3RegionPage;
typedef struct { size_t page; uint64_t number; uint32_t component; size_t offset; } N3RegionField;
typedef struct { const N3RegionPage *pages; const N3RegionField *fields; size_t count;
    uint64_t *dirty, *budget, *fuel; const uint32_t *rows; size_t births; } N3RegionContext;
typedef uint32_t (*N3RegionEntry)(const N3RegionContext *, void *);
typedef struct N3RegionPlan N3RegionPlan;
N3RegionPlan *n3_v1_region_plan_new(void);
void n3_v1_region_plan_free(N3RegionPlan *);
void n3_v1_region_bind(N3RegionPlan *, const N3FieldSpan *, uint64_t page);
uint32_t n3_v1_entity_slot(const N3World *, uint64_t born, uint32_t *slot);
uint32_t n3_v1_with_region(N3World *, const N3RegionPlan *, uint64_t *budget, uint64_t *fuel, N3RegionEntry, void *);
uint32_t n3_v1_with_region_page(N3World *, const N3FieldSpan *, uint64_t number,
    uint64_t *budget, uint64_t *fuel, N3RegionEntry, void *);
/* 区域内的物理字槽。只能使用本次入口内 n3_region_bind_word 的成功结果；
   不跨回调、宿主调用、让出、结构修改或帧边界，不进入续体。绑定验证逻辑根，
   此后的单次读写仍比较安装号；失败不触碰输出或撤销。 */
typedef struct { size_t field; uint64_t install; uint32_t row; } N3RegionWord;
static inline uint32_t n3_region_bind_word(const N3RegionContext *ctx, size_t slot, N3Root root, N3RegionWord *out) {
    if (slot >= ctx->count || root.kind != N3_COMPONENT || !root.install) return N3_INVALID_LOCATION;
    const N3RegionField *field = ctx->fields + slot;
    if (root.id != field->component || root.born - 1 >= ctx->births) return N3_INVALID_LOCATION;
    uint32_t row = ctx->rows[root.born - 1];
    if (!row || row / 64 != field->number) return N3_INVALID_LOCATION;
    row %= 64;
    if (ctx->pages[field->page].stamps[row] != root.install) return N3_INVALID_LOCATION;
    out->field = slot;
    out->install = root.install;
    out->row = row;
    return N3_OK;
}
static inline uint32_t n3_region_load_word(const N3RegionContext *ctx, N3RegionWord word, uint64_t *out) {
    const N3RegionField *field = ctx->fields + word.field;
    const N3RegionPage *page = ctx->pages + field->page;
    if (page->stamps[word.row] != word.install) return N3_INVALID_LOCATION;
    *out = page->words[word.row * page->stride + field->offset];
    return N3_OK;
}
static inline void n3_region_backup_words(uint64_t *dirty, uint64_t bit, const N3RegionPage *page) {
    if (!(*dirty & bit)) {
        memcpy(page->before, page->words, 64 * page->stride * sizeof(uint64_t));
        *dirty |= bit;
    }
}
static inline void n3_region_backup(const N3RegionContext *ctx, size_t page_index, const N3RegionPage *page) {
    n3_region_backup_words(ctx->dirty + page_index / 64, UINT64_C(1) << (page_index % 64), page);
}
/* 区域内固定字段页；生成段可在循环外载入基址、步长和脏位。
   下列访问只接受本次入口用同一字段槽绑定的字槽；页视图和字槽都不能逃逸。 */
typedef struct { N3RegionPage page; size_t offset; uint64_t *dirty, bit; } N3RegionWordPage;
static inline uint32_t n3_region_bind_word_page(const N3RegionContext *ctx, size_t slot, N3RegionWordPage *out) {
    if (slot >= ctx->count) return N3_INVALID_LOCATION;
    const N3RegionField *field = ctx->fields + slot;
    out->page = ctx->pages[field->page];
    out->offset = field->offset;
    out->dirty = ctx->dirty + field->page / 64;
    out->bit = UINT64_C(1) << (field->page % 64);
    return N3_OK;
}
static inline uint32_t n3_region_store_page_word(const N3RegionWordPage *view, N3RegionWord word, uint64_t value) {
    const N3RegionPage *page = &view->page;
    if (page->stamps[word.row] != word.install) return N3_INVALID_LOCATION;
    n3_region_backup_words(view->dirty, view->bit, page);
    page->words[word.row * page->stride + view->offset] = value;
    return N3_OK;
}
static inline uint32_t n3_region_store_word(const N3RegionContext *ctx, N3RegionWord word, uint64_t value) {
    const N3RegionField *field = ctx->fields + word.field;
    const N3RegionPage *page = ctx->pages + field->page;
    if (page->stamps[word.row] != word.install) return N3_INVALID_LOCATION;
    n3_region_backup(ctx, field->page, page);
    page->words[word.row * page->stride + field->offset] = value;
    return N3_OK;
}
static inline const N3RegionPage *n3_region_page(const N3RegionContext *ctx, size_t slot, N3Root root) {
    N3RegionWord word;
    if (n3_region_bind_word(ctx, slot, root, &word)) return NULL;
    return ctx->pages + ctx->fields[word.field].page;
}
static inline uint32_t n3_region_load(const N3RegionContext *ctx, size_t slot, N3Root root, uint64_t *out) {
    N3RegionWord word;
    if (n3_region_bind_word(ctx, slot, root, &word)) return N3_INVALID_LOCATION;
    const N3RegionField *field = ctx->fields + word.field;
    const N3RegionPage *page = ctx->pages + field->page;
    *out = page->words[word.row * page->stride + field->offset];
    return N3_OK;
}
static inline uint32_t n3_region_store(const N3RegionContext *ctx, size_t slot, N3Root root, uint64_t value) {
    N3RegionWord word;
    if (n3_region_bind_word(ctx, slot, root, &word)) return N3_INVALID_LOCATION;
    const N3RegionField *field = ctx->fields + word.field;
    const N3RegionPage *page = ctx->pages + field->page;
    n3_region_backup(ctx, field->page, page);
    page->words[word.row * page->stride + field->offset] = value;
    return N3_OK;
}
N3World *n3_v1_new(void);
N3Reference *n3_v1_reference_new(void);
void n3_v1_reference_free(N3Reference *);
void n3_v1_reference_begin(N3Reference *);
void n3_v1_reference_finish(N3Reference *,uint32_t rollback);
uint32_t n3_v1_reference_command(N3Reference *,const uint8_t *,size_t,N3Bytes *);
void n3_v1_free(N3World *);
void n3_v1_begin(N3World *);
void n3_v1_finish(N3World *, uint32_t rollback);
uint32_t n3_v1_command(N3World *, const uint8_t *, size_t, N3Bytes *);
void n3_v1_bytes_free(N3Bytes);
uint32_t n3_v1_words(N3World *, N3Root, uint32_t has_side, uint32_t side, uint64_t **out);
uint32_t n3_v1_array(N3World *, N3Root, uint32_t has_side, uint32_t side, uint64_t **out,size_t *len);
uint32_t n3_v1_key(const N3World *, N3Root, int32_t key, uint64_t *out);
static inline uint64_t n3_load(const uint64_t *base,size_t offset){return base[offset];}
static inline void n3_store(uint64_t *base,size_t offset,uint64_t value){base[offset]=value;}
uint32_t n3_v1_query(const uint8_t *, size_t, N3Query **);
void n3_v1_query_free(N3Query *);
N3Cursor *n3_v1_open(N3World *, const N3Query *);
void n3_v1_reopen(N3World *, const N3Query *,N3Cursor *);
uint32_t n3_v1_next(const N3World *, N3Cursor *, uint64_t *born);
void n3_v1_cursor_free(N3Cursor *);

/* 区域 ABI v2，独立于 v1。装载时链接字段，运行时只传密集列号、字偏移及宽度。
   每页 64 行；组件槽从 1 开始，资源只用页 0 行 0。安装号 0 表示未安装，
   已初始化的资源行用 1 表示活性。平铺页按 stride 寻址，混合布局页按行指针寻址。
   字段可包含不带动态见证的定长积；不可跨数组、映射、和型或堆引用。

   登记的字段及已冻结查询的列在同步入口内有效。不要自行构造列号、改描述符，
   或从未链接列读写。不可保存指针、重入世界、切换归属、调用宿主或让出。
   结构调用和动态操作在返回后执行。可保存的是逻辑根、游标、已求值的字与续点。
   根探测、投影和读写各在原位点检查；不能靠后续读写替代独立的父位置检查。

   写准备返回 N3_REGION_BACKUP 时，先在调用方帧保存此写入的续点与已求操作数，
   再原样返回；运行时释放借用、执行普通页屏障、从同一入口重进。不能重扣账本、
   重进查询下一行，或重放已完成的操作。N3_REGION_FAULT 不由运行时吞掉或提前回滚；
   外壳结合当时帧号和段号，把句柄翻译成已实例化节点身份，并按整帧协议处理。
   两个余额指针直接借用；按现有 Charge/归属规则更新，辅助函数不决定计量。 */
enum { N3_REGION_BACKUP = 6, N3_REGION_FAULT = 7 };
typedef struct N3RegionPlanV2 N3RegionPlanV2;
typedef struct N3InstallPlan N3InstallPlan;
typedef struct { size_t column, root_column, offset, width; uint32_t kind; } N3RegionFieldV2;
typedef struct { uint64_t site; uint32_t operation, kind; } N3RegionFaultV2;
typedef struct { const uint64_t *stamps; uint64_t *words; uint64_t *const *rows; uint32_t dirty; } N3RegionPageV2;
typedef struct { const N3RegionPageV2 *pages; size_t count, stride; } N3RegionColumnV2;
typedef struct { size_t column, number; } N3RegionBackupV2;
typedef struct {
    const N3RegionColumnV2 *columns;
    const uint64_t *owners;
    size_t slots;
    const uint32_t *rows;
    size_t births;
    uint64_t *budget, *fuel;
    N3RegionBackupV2 *backup;
    N3RegionFaultV2 *fault;
    const uint64_t *candidates;
    size_t candidate_words, *next;
    const size_t *required, *without, *optional;
    size_t required_count, without_count, optional_count;
    uint32_t recheck;
} N3RegionContextV2;
typedef uint32_t (*N3RegionEntryV2)(const N3RegionContextV2 *, void *);
typedef struct { uint64_t born; uint32_t slot; } N3RegionEntityV2;
typedef struct { N3RegionEntityV2 entity; size_t candidate; } N3RegionRowV2;

N3RegionPlanV2 *n3_v2_region_plan_new(const N3World *);
void n3_v2_region_plan_free(N3RegionPlanV2 *);
uint32_t n3_v2_region_link_component(const N3World *, N3RegionPlanV2 *, uint32_t component, size_t *);
uint32_t n3_v2_region_link_field(const N3World *, N3RegionPlanV2 *, uint32_t kind, uint32_t id,
    const uint32_t *path, size_t len, N3RegionFieldV2 *);
/* 可传空游标。计划是每会话可复用的描述符工作区，不能并发或递归借用。
   故障输出只在 N3_REGION_FAULT 时有值。 */
uint32_t n3_v2_with_region(N3World *, N3RegionPlanV2 *, N3Cursor *, uint64_t *budget, uint64_t *fuel,
    N3RegionFaultV2 *, N3RegionEntryV2, void *);
/* 这些冷结构入口只在区域外调用；动态值安装沿原共享世界入口。 */
N3InstallPlan *n3_v2_install_plan(const N3World *, uint32_t component);
void n3_v2_install_plan_free(N3InstallPlan *);
uint32_t n3_v2_install_words(N3World *, const N3InstallPlan *, uint64_t born, const uint64_t *words, size_t len, N3Root *);
uint64_t n3_v2_spawn(N3World *);
uint32_t n3_v2_destroy(N3World *, uint64_t born);
uint32_t n3_v2_destroy_root(N3World *, N3Root);

static inline N3RegionEntityV2 n3_region_v2_entity(const N3RegionContextV2 *ctx, uint64_t born) {
    N3RegionEntityV2 result = {born, born - 1 < ctx->births ? ctx->rows[born - 1] : 0};
    return result;
}
static inline const N3RegionPageV2 *n3_region_v2_page(const N3RegionContextV2 *ctx, size_t column, uint32_t slot) {
    if (column == SIZE_MAX) return NULL;
    const N3RegionColumnV2 *view = ctx->columns + column;
    size_t number = slot / 64;
    if (number >= view->count || !view->pages[number].stamps) return NULL;
    return view->pages + number;
}
static inline uint64_t n3_region_v2_stamp(const N3RegionContextV2 *ctx, size_t column, uint32_t slot) {
    const N3RegionPageV2 *page = n3_region_v2_page(ctx, column, slot);
    return page ? page->stamps[slot % 64] : 0;
}
static inline int n3_region_v2_live(const N3RegionContextV2 *ctx, N3RegionEntityV2 entity) {
    return entity.born && (size_t)entity.slot - 1 < ctx->slots && ctx->owners[entity.slot - 1] == entity.born;
}
static inline uint64_t n3_region_v2_component(const N3RegionContextV2 *ctx, size_t column, N3RegionEntityV2 entity) {
    return n3_region_v2_live(ctx, entity) ? n3_region_v2_stamp(ctx, column, entity.slot) : 0;
}
static inline uint32_t n3_region_v2_check_root(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install) {
    if (field.kind == N3_RESOURCE)
        return n3_region_v2_stamp(ctx, field.root_column, 0) ? N3_OK : N3_INVALID_LOCATION;
    return install && n3_region_v2_component(ctx, field.root_column, entity) == install ? N3_OK : N3_INVALID_LOCATION;
}
static inline const N3RegionPageV2 *n3_region_v2_checked(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install, uint32_t *slot) {
    if (field.kind == N3_RESOURCE) { *slot = 0; install = 1; }
    else {
        if (!install || !n3_region_v2_live(ctx, entity)) return NULL;
        *slot = entity.slot;
    }
    const N3RegionPageV2 *page = n3_region_v2_page(ctx, field.column, *slot);
    return page && page->stamps[*slot % 64] == install ? page : NULL;
}
static inline uint64_t *n3_region_v2_address(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    const N3RegionPageV2 *page, uint32_t row) {
    if (!field.width) return NULL;
    uint64_t *base = page->rows ? page->rows[row] : page->words + row * ctx->columns[field.column].stride;
    return base + field.offset;
}
static inline uint32_t n3_region_v2_read(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install, const uint64_t **out) {
    uint32_t slot;
    const N3RegionPageV2 *page = n3_region_v2_checked(ctx, field, entity, install, &slot);
    if (!page) return N3_INVALID_LOCATION;
    *out = n3_region_v2_address(ctx, field, page, slot % 64);
    return N3_OK;
}
static inline uint32_t n3_region_v2_write(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install, uint64_t **out) {
    uint32_t slot;
    const N3RegionPageV2 *page = n3_region_v2_checked(ctx, field, entity, install, &slot);
    if (!page) return N3_INVALID_LOCATION;
    if (!page->dirty) {
        ctx->backup->column = field.column;
        ctx->backup->number = slot / 64;
        return N3_REGION_BACKUP;
    }
    *out = n3_region_v2_address(ctx, field, page, slot % 64);
    return N3_OK;
}
static inline uint32_t n3_region_v2_fault(const N3RegionContextV2 *ctx, uint32_t kind, uint64_t site, uint32_t operation) {
    ctx->fault->site = site;
    ctx->fault->operation = operation;
    ctx->fault->kind = kind;
    return N3_REGION_FAULT;
}

/* 游标由调用方帧持有（n3_v1_open/续体原 Cursor），只在 QueryOpen 位点冻结。
   页迭代按逻辑出生号分组，不能用物理页顺序替代：回收槽会打乱出生顺序。
   已冻结候选只在拓扑改变后重验；可选项在原绑定点探测并复制当前值，辅助函数只给安装号。 */
static inline uint32_t n3_region_v2_query_page(const N3RegionContextV2 *ctx, uint64_t *out) {
    if (!ctx->next || *ctx->next >= ctx->candidate_words) return N3_END;
    *out = ctx->candidates[*ctx->next] / 64;
    return N3_OK;
}
static inline uint32_t n3_region_v2_query_row(const N3RegionContextV2 *ctx, uint64_t page, N3RegionRowV2 *out) {
    if (!ctx->next) return N3_END;
    while (*ctx->next < ctx->candidate_words) {
        size_t index = *ctx->next;
        uint64_t born = ctx->candidates[index];
        if (born / 64 != page) return N3_END;
        *ctx->next += 1 + ctx->required_count;
        N3RegionEntityV2 entity = n3_region_v2_entity(ctx, born);
        if (ctx->recheck) {
            if (!entity.slot) continue;
            size_t term = 0;
            for (; term < ctx->required_count; ++term)
                if (n3_region_v2_stamp(ctx, ctx->required[term], entity.slot) != ctx->candidates[index + 1 + term]) break;
            if (term != ctx->required_count) continue;
            for (term = 0; term < ctx->without_count; ++term)
                if (n3_region_v2_stamp(ctx, ctx->without[term], entity.slot)) break;
            if (term != ctx->without_count) continue;
        }
        out->entity = entity;
        out->candidate = index;
        return N3_OK;
    }
    return N3_END;
}
static inline uint64_t n3_region_v2_query_required(const N3RegionContextV2 *ctx, N3RegionRowV2 row, size_t term) {
    return ctx->candidates[row.candidate + 1 + term];
}
static inline uint64_t n3_region_v2_query_optional(const N3RegionContextV2 *ctx, N3RegionRowV2 row, size_t term) {
    return n3_region_v2_stamp(ctx, ctx->optional[term], row.entity.slot);
}
#ifdef __cplusplus
}
#endif
#endif
