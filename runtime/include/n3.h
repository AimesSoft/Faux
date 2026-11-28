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
#ifdef __cplusplus
}
#endif
#endif
