#ifndef FAUX_N3_V1_H
#define FAUX_N3_V1_H
#include <stddef.h>
#include <stdint.h>
#if defined(__clang__) && !__STDC_HOSTED__
#define N3_COPY __builtin_memcpy
#else
#include <string.h>
#define N3_COPY memcpy
#endif
#ifdef __cplusplus
extern "C" {
#endif
typedef struct N3World N3World;
typedef struct N3Reference N3Reference;
typedef struct N3Query N3Query;
typedef struct N3Cursor N3Cursor;
typedef struct N3Snapshot N3Snapshot;
/* 所有 JSON 输入在长度为零时允许空指针，空输入返回 N3_INVALID_JSON。
   失败时不写输出。 */
uint32_t n3_v1_snapshot(const N3World *,const uint8_t *place,size_t,N3Snapshot **);
/* 快照可写回布局相同的有效位置。布局或见证不同则返回 N3_INVALID_LOCATION，
   原位置不变，快照仍归调用者所有。 */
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
/* rows 只覆盖前 births 个出生号。超出前缀的实体按当前存活目录查找。 */
typedef uint32_t (*N3SlotLookup)(const void *, uint64_t);
static inline uint32_t n3_slot(const uint32_t *rows, size_t births, const void *sparse, N3SlotLookup lookup, uint64_t born) {
    return born - 1 < births ? rows[born - 1] : (lookup ? lookup(sparse, born) : 0);
}
typedef struct { const N3RegionPage *pages; const N3RegionField *fields; size_t count;
    uint64_t *dirty, *budget, *fuel; const uint32_t *rows; size_t births;
    const void *sparse; N3SlotLookup lookup; } N3RegionContext;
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
    if (root.id != field->component) return N3_INVALID_LOCATION;
    uint32_t row = n3_slot(ctx->rows, ctx->births, ctx->sparse, ctx->lookup, root.born);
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
        N3_COPY(page->before, page->words, 64 * page->stride * sizeof(uint64_t));
        *dirty |= bit;
    }
}
#undef N3_COPY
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
/* array 只借出单字标量数组，key 只读取单字标量值。
   根种类、容器布局或位置见证不匹配时返回 N3_INVALID_LOCATION。 */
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

   会话的各入口可共用链接计划，列和数组按该计划统一编号。链接计划与世界的页目录
   可跨帧复用；ctx、候选和两本账只在本次入口内有效。
   世界只重发新登记列和已变更或重借的页；帧提交和撤销通过同一规则刷新脏位和载荷。
   目录中可能包含同一世界的其他计划所登记的列，不授予当前计划访问这些列的权限。
   登记的字段及已冻结查询在同步入口内有效。查询只通过 query_* 入口：
   未改变结构时，必需安装号来自冻结候选，排除列无需借用；可选绑定仍读当前安装号。
   只登记组件根或筛选项不借用载荷，不能用它们的列号构造字段。不要自行构造列号、改描述符，
   或从未链接列读写。任何回调之前都必须结束所有直访；回调后从同一个 ctx 重新加载
   目录、页、行地址及查询描述符，不得缓存这些指针跨回调。可保存逻辑根、安装号、
   已求值的字和调用方游标；切换活动游标会使前一个查询的物理候选索引不可用。
   根探测、投影和读写各在原位点检查；不能靠后续读写替代独立的父位置检查。

   冷写屏障先验证目标，再测脏位；仅干净页调用
   n3_region_v2_backup。事务内备份旧页，就地刷目标描述符并置脏；事务外不取检查点。
   回调不改变拓扑、安装号、游标或两本账。成功后从
   目录重新取地址再写。不退出区域、不建续点。失败在当前写操作原位点报告。
   N3_REGION_FAULT 不由运行时吞掉或提前回滚；
   托管入口用会话位点编号写 fault.site；外壳按会话位点表还原节点身份，结合帧号和段号处理。
   n3_region_v2_host 在区内同步分发生命周期、动态容器、事件、宿主请求等原桥操作。
   操作号和输入输出包由会话桥定义。托管入口的操作数包带发起入口的编号，桥据此查该入口的描述符表。
   参数、结果、计量标志和缓冲按次传入。包只能引用调用方的存储，不得借用世界或 ctx 内部。
   仅启用宿主桥的入口可调用它。回调可改变拓扑；返回前运行时刷新受影响的描述符（包含失败返回），
   不重冻老候选、不重置游标进度、不替桥计费。桥只可使用本次收到的世界和两本账，
   不得从其他别名访问它们，不得替换世界、改变会话布局、
   开始或结束事务、让出或跨边界展开。桥可以同步进入另一个区域，条件是用另一份计划。
   操作号 17 到 20、26、28、29（文本相等、拼接、数值格式化、外部函数、取事件、文本与码点互换）
   被运行时当作只读：返回后不刷新任何描述符。桥在这些操作号上不得改世界、游标或数组；要改，就换一个操作号。
   回调的故障在当前语义位点报告；只有实际挂起、步结束或终止故障才退出区域。
   余额按现有 Charge/归属规则更新，辅助函数不决定计量。重新编译旧区域镜像。

   资源数组的追加在区内完成。数组长度只有一份，在运行时里；视图给出它的地址。
   原位点先复验父数组安装，再看尾页：*len < tail.limit 时就地写下一行的字，
   从 ctx->witness 前增取一个新见证写进该行，长度加一；否则调 array_push 回调，
   由运行时备份父记录页、写时复制数组堆和尾页、必要时新建一页后追加。快路径只在
   父记录页已在本帧撤销账里（或不在帧内）、数组堆与尾页都独占时开启，所以回滚恢复的
   旧行指向未被写过的旧堆和旧页；长度与见证计数器都随帧恢复。运行时在每次回调前后、
   故障和出区时看到的长度都是当前值，不需要写回。追加不计费；带计费的调用在原计费位点扣。 */
enum { N3_REGION_FAULT = 7 };
typedef struct N3RegionPlanV2 N3RegionPlanV2;
typedef struct N3RegionCursorSlotV2 N3RegionCursorSlotV2;
typedef struct N3InstallPlan N3InstallPlan;
typedef struct { size_t column, root_column, offset, width; uint32_t kind; } N3RegionFieldV2;
/* kind 的低位是根种类；高位表示只读定长和型。首字是会话变体编号，
   后接仅活动分支的载荷；不产生分支位置见证。和型写入仍走宿主编辑。 */
#define N3_REGION_READ_ONLY UINT32_C(0x80000000)
/* 和型只读句柄，extent 是辅助函数所用的私有表示，不能传给字段写入入口。 */
typedef struct { N3RegionFieldV2 extent; } N3RegionSumV2;
typedef struct { uint64_t site; uint32_t operation, kind; } N3RegionFaultV2;
typedef struct { const uint64_t *stamps; uint64_t *words; uint64_t *const *rows; uint32_t dirty; } N3RegionPageV2;
typedef struct { const N3RegionPageV2 *pages; size_t count, stride; } N3RegionColumnV2;
typedef struct { size_t index, root_column, column, width; } N3RegionArrayV2;
/* words 只在本页可就地写时非空；values 对共享页也有效，只能读。两者同指一页时地址相同。 */
typedef struct { const uint64_t *stamps; uint64_t *words; const uint64_t *values; } N3RegionArrayPageV2;
/* 追加尾页。*len < limit 时下一个元素落在尾页第 *len % 64 行，且此刻：父记录页已在本帧
   撤销账里（或不在帧内），数组堆和尾页都独占，该行及其后各行的见证为 0。limit 为 0 时
   快路径关闭，stamps、words 为空。只由 n3_region_v2_array_push 使用。 */
typedef struct { uint64_t *stamps, *words; size_t limit; } N3RegionArrayTailV2;
/* len 指向运行时的数组长度本身，不是副本；只有 n3_region_v2_array_push 写它。
   epoch 是容器代数。视图结构本身只读，回调后从 ctx->arrays 重取。 */
typedef struct { const N3RegionArrayPageV2 *pages; size_t *len; uint64_t epoch; N3RegionArrayTailV2 tail; } N3RegionArrayViewV2;
typedef struct { size_t index; uint64_t epoch, stamp; } N3RegionElementV2;
typedef struct N3RegionContextV2 N3RegionContextV2;
typedef struct {
    uint32_t (*backup)(const N3RegionContextV2 *, size_t column, size_t number);
    uint32_t (*host)(const N3RegionContextV2 *, uint32_t operation, void *operands);
    uint32_t (*array_backup)(const N3RegionContextV2 *, size_t array, size_t number);
    /* 追加慢路径：备份父记录页，独占数组堆与尾页（尾页满则新建一页），发一个新见证，
       追加 item 的 width 个字。只接受已在原位点复验过父位置的数组；返回 N3_OK。 */
    uint32_t (*array_push)(const N3RegionContextV2 *, size_t array, const uint64_t *item);
} N3RegionCallbacksV2;
struct N3RegionContextV2 {
    const N3RegionColumnV2 *columns;
    const uint64_t *owners;
    size_t slots;
    const uint32_t *rows;
    size_t births;
    uint64_t *budget, *fuel;
    void *callback_data;
    N3RegionFaultV2 *fault;
    const uint64_t *candidates;
    size_t candidate_words, *next;
    const size_t *required, *without, *optional;
    size_t required_count, without_count, optional_count;
    uint32_t recheck;
    const N3RegionCallbacksV2 *callbacks;
    const N3RegionArrayViewV2 *arrays;
    /* 世界的见证计数器本身（与运行时共用，回滚时随帧恢复）。运行时在入口初次刷新之后、
       每个回调返回之前重写本字段。只有 n3_region_v2_array_push 前增一次取号；
       不得另存号码或自行改写，回调后从 ctx 重读。 */
    uint64_t *witness;
    const void *sparse;
    N3SlotLookup lookup;
};
typedef uint32_t (*N3RegionEntryV2)(const N3RegionContextV2 *, void *);
typedef uint32_t (*N3RegionHostV2)(N3World *, N3RegionCursorSlotV2 *, uint64_t *budget, uint64_t *fuel,
    N3RegionFaultV2 *, uint32_t operation, void *operands, void *host_data);
typedef struct { uint64_t born; uint32_t slot; } N3RegionEntityV2;
typedef struct { N3RegionEntityV2 entity; size_t candidate; } N3RegionRowV2;

N3RegionPlanV2 *n3_v2_region_plan_new(const N3World *);
void n3_v2_region_plan_free(N3RegionPlanV2 *);
uint32_t n3_v2_region_link_component(const N3World *, N3RegionPlanV2 *, uint32_t component, size_t *);
uint32_t n3_v2_region_link_field(const N3World *, N3RegionPlanV2 *, uint32_t kind, uint32_t id,
    const uint32_t *path, size_t len, N3RegionFieldV2 *);
/* 末端须为和型，各分支载荷须为定长积或标量（含空）。路径只穿过静态字段。 */
uint32_t n3_v2_region_link_sum(const N3World *, N3RegionPlanV2 *, uint32_t kind, uint32_t id,
    const uint32_t *path, size_t len, N3RegionSumV2 *);
/* 资源静态路径；仅接受元素为平铺定长记录的数组。长度在原 Index 位点检查。 */
uint32_t n3_v2_region_link_array(const N3World *, N3RegionPlanV2 *, uint32_t resource,
    const uint32_t *path, size_t len, N3RegionArrayV2 *);
/* 装载时按同一会话字段编号读取元素内的字偏移与宽度；两个输出不重叠。 */
uint32_t n3_v2_region_array_element_extent(const N3World *, const N3RegionPlanV2 *, N3RegionArrayV2,
    const uint32_t *path, size_t len, size_t *offset, size_t *width);
/* 可传空游标。计划是每会话可复用的描述符工作区，不能并发或递归借用。
   故障输出只在 N3_REGION_FAULT 时有值。 */
uint32_t n3_v2_with_region(N3World *, N3RegionPlanV2 *, N3Cursor *, uint64_t *budget, uint64_t *fuel,
    N3RegionFaultV2 *, N3RegionEntryV2, void *);
/* 游标槽由调用方帧持有；set 在区域外或桥内打开查询，传空查询关闭。 */
N3RegionCursorSlotV2 *n3_v2_region_cursor_new(void);
void n3_v2_region_cursor_free(N3RegionCursorSlotV2 *);
void n3_v2_region_cursor_set(N3World *, N3RegionCursorSlotV2 *, const N3Query *);
uint32_t n3_v2_with_region_host(N3World *, N3RegionPlanV2 *, N3RegionCursorSlotV2 *, uint64_t *budget, uint64_t *fuel,
    N3RegionFaultV2 *, N3RegionEntryV2, void *entry_data, N3RegionHostV2, void *host_data);
/* 冷结构入口可在区域外或使用回调借到的世界调用；动态值安装沿原共享世界入口。 */
N3InstallPlan *n3_v2_install_plan(const N3World *, uint32_t component);
void n3_v2_install_plan_free(N3InstallPlan *);
uint32_t n3_v2_install_words(N3World *, const N3InstallPlan *, uint64_t born, const uint64_t *words, size_t len, N3Root *);
uint64_t n3_v2_spawn(N3World *);
uint32_t n3_v2_destroy(N3World *, uint64_t born);
uint32_t n3_v2_destroy_root(N3World *, N3Root);

/* 描述符加载计数（只用于量具）：定义 N3_DESCRIPTOR_COUNT 后，每次解引用 ctx->columns[…]（页表或步长）
   与 ctx->arrays[…]（数组视图）各加一；未定义时不产生任何代码。计数器由区域代码所在的库定义。 */
#ifdef N3_DESCRIPTOR_COUNT
extern uint64_t n3_descriptor_loads;
#define N3_DESCRIPTOR_LOAD() (++n3_descriptor_loads)
#else
#define N3_DESCRIPTOR_LOAD() ((void)0)
#endif
static inline N3RegionEntityV2 n3_region_v2_entity(const N3RegionContextV2 *ctx, uint64_t born) {
    N3RegionEntityV2 result = {born, n3_slot(ctx->rows, ctx->births, ctx->sparse, ctx->lookup, born)};
    return result;
}
static inline const N3RegionPageV2 *n3_region_v2_page(const N3RegionContextV2 *ctx, size_t column, uint32_t slot) {
    if (column == SIZE_MAX) return NULL;
    const N3RegionColumnV2 *view = ctx->columns + column;
    N3_DESCRIPTOR_LOAD();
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
    if ((field.kind & ~N3_REGION_READ_ONLY) == N3_RESOURCE)
        return n3_region_v2_stamp(ctx, field.root_column, 0) ? N3_OK : N3_INVALID_LOCATION;
    return install && n3_region_v2_component(ctx, field.root_column, entity) == install ? N3_OK : N3_INVALID_LOCATION;
}
static inline const N3RegionPageV2 *n3_region_v2_checked(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install, uint32_t *slot) {
    if ((field.kind & ~N3_REGION_READ_ONLY) == N3_RESOURCE) { *slot = 0; install = 1; }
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
    uint64_t *base;
    if (page->rows) base = page->rows[row];
    else { N3_DESCRIPTOR_LOAD(); base = page->words + row * ctx->columns[field.column].stride; }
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
/* 字面量也用普通资源契约：链接空路径。若 Resource 只构造逻辑根，则仅在
   原 Read 点调用上面的 n3_region_v2_read（零宽也查安装），不提前报错。
   若位置能逃逸，仍须按普通规则物化位置；否则只保存链接句柄，不分配 N3Place。
   名称不是只读证明，不得把链接时的值烘进镜像。 */
/* 第一层 Field 检查基列；如果路径穿过扩展侧列，后续 Field 检查侧列。 */
static inline uint32_t n3_region_v2_check_array_root(const N3RegionContextV2 *ctx, N3RegionArrayV2 array) {
    return n3_region_v2_stamp(ctx, array.root_column, 0) == 1 ? N3_OK : N3_INVALID_LOCATION;
}
static inline uint32_t n3_region_v2_check_array_parent(const N3RegionContextV2 *ctx, N3RegionArrayV2 array) {
    return n3_region_v2_stamp(ctx, array.column, 0) == 1 ? N3_OK : N3_INVALID_LOCATION;
}
/* 原 ArrayLength 位点：复验父数组安装，失败报 N3_INVALID_LOCATION 且不写输出；
   成功时给出当前长度。是否超出 i32 由调用方在同一位点随后检查。 */
static inline uint32_t n3_region_v2_array_len(const N3RegionContextV2 *ctx, N3RegionArrayV2 array, size_t *out) {
    if (n3_region_v2_stamp(ctx, array.column, 0) != 1) return N3_INVALID_LOCATION;
    N3_DESCRIPTOR_LOAD();
    *out = *ctx->arrays[array.index].len;
    return N3_OK;
}
static inline uint32_t n3_region_v2_array_index(const N3RegionContextV2 *ctx, N3RegionArrayV2 array,
    int32_t index, N3RegionElementV2 *out) {
    const size_t at = (size_t)index;
    const N3RegionArrayViewV2 *view = &ctx->arrays[array.index];
    N3_DESCRIPTOR_LOAD();
    if (n3_region_v2_stamp(ctx, array.column, 0) != 1 || at >= *view->len) return N3_INVALID_LOCATION;
    *out = (N3RegionElementV2){at, view->epoch, view->pages[at / 64].stamps[at % 64]};
    return N3_OK;
}
/* 复验父数组安装（array.column 行 0）、数组代数、长度与元素见证，不访问载荷、不调用回调。
   用在元素之后的静态 Field 原位点：平铺元素内的静态字段没有自己的见证，
   该位点只需复验元素本身；Index 之后若没有任何回调，这次复验必然成功，可以省去。 */
static inline uint32_t n3_region_v2_check_array_element(const N3RegionContextV2 *ctx, N3RegionArrayV2 array,
    N3RegionElementV2 element) {
    const N3RegionArrayViewV2 *view = &ctx->arrays[array.index];
    N3_DESCRIPTOR_LOAD();
    if (n3_region_v2_stamp(ctx, array.column, 0) != 1 || element.epoch != view->epoch || element.index >= *view->len)
        return N3_INVALID_LOCATION;
    return view->pages[element.index / 64].stamps[element.index % 64] == element.stamp ? N3_OK : N3_INVALID_LOCATION;
}
/* 原 Read 点：复验同上，成功给出该元素 width 个字的只读地址（会话布局，实体字是逻辑出生号）。
   共享页同样可读，不备份、不分离、不调用回调。字段读按 n3_v2_region_array_element_extent
   的偏移取字。地址用完即弃，任何回调后重取。 */
static inline uint32_t n3_region_v2_array_read(const N3RegionContextV2 *ctx, N3RegionArrayV2 array,
    N3RegionElementV2 element, const uint64_t **out) {
    if (n3_region_v2_check_array_element(ctx, array, element)) return N3_INVALID_LOCATION;
    N3_DESCRIPTOR_LOAD();
    *out = ctx->arrays[array.index].pages[element.index / 64].values + element.index % 64 * array.width;
    return N3_OK;
}
/* 原 Write 点复验当前安装与元素见证。成功后只写 width 个字，不改见证。
   冷屏障备份父记录页并分离目标数组页；不得跨它或任何其他回调缓存地址。
   下标见证是逻辑位置，必须与签发它的同一个数组路径配对使用。 */
static inline uint32_t n3_region_v2_array_write(const N3RegionContextV2 *ctx, N3RegionArrayV2 array,
    N3RegionElementV2 element, uint64_t **out) {
    const size_t number = element.index / 64, row = element.index % 64;
    if (n3_region_v2_check_array_element(ctx, array, element)) return N3_INVALID_LOCATION;
    N3_DESCRIPTOR_LOAD();
    const N3RegionArrayPageV2 *page = &ctx->arrays[array.index].pages[number];
    if (!array.width) { *out = NULL; return N3_OK; }
    if (!page->words) {
        const uint32_t status = ctx->callbacks->array_backup(ctx, array.index, number);
        if (status) return status;
        N3_DESCRIPTOR_LOAD();
        page = &ctx->arrays[array.index].pages[number];
    }
    *out = page->words + row * array.width;
    return N3_OK;
}
/* 原 push 位点（带计费的调用在其计费位点之后）。先复验父数组安装，失败报 N3_INVALID_LOCATION
   且不写任何东西。快路径就地写尾页一行：元素字、新见证、长度加一，三处写之间没有回调。
   慢路径走 array_push 回调。调用方一律按回调对待：之后从 ctx 重取全部地址；已签发的元素
   见证仍有效（追加保留全部旧成员）。item 指向调用方自己的 width 个字，不得指向世界或
   ctx 借出的地址；width 为 0 时可空。字按会话布局排列，整数字是该值的 64 位补码（有符号
   符号扩展，无符号零扩展），追加不做任何转换。不计费，不产生位置。 */
static inline uint32_t n3_region_v2_array_push(const N3RegionContextV2 *ctx, N3RegionArrayV2 array,
    const uint64_t *item) {
    if (n3_region_v2_stamp(ctx, array.column, 0) != 1) return N3_INVALID_LOCATION;
    const N3RegionArrayViewV2 *view = &ctx->arrays[array.index];
    N3_DESCRIPTOR_LOAD();
    const size_t at = *view->len;
    if (at >= view->tail.limit) return ctx->callbacks->array_push(ctx, array.index, item);
    const size_t row = at % 64;
    if (array.width) {
        uint64_t *target = view->tail.words + row * array.width;
        for (size_t word = 0; word < array.width; ++word) target[word] = item[word];
    }
    view->tail.stamps[row] = ++*ctx->witness;
    *view->len = at + 1;
    return N3_OK;
}
/* 在原父根检查位点使用，不代替后续读或分支投影的见证校验。 */
static inline uint32_t n3_region_v2_check_sum_root(const N3RegionContextV2 *ctx, N3RegionSumV2 sum,
    N3RegionEntityV2 entity, uint64_t install) {
    return n3_region_v2_check_root(ctx, sum.extent, entity, install);
}
/* 原读取位点校验目标列安装号。out[0] 是会话变体编号，活动载荷从 out[1] 开始，
   长度与字段顺序由该变体的装载布局决定。不要读非活动格；用完即弃，回调后重取。
   这是值读取，不产生分支位置见证。写和型仍走宿主编辑以维护分支见证。 */
static inline uint32_t n3_region_v2_read_sum(const N3RegionContextV2 *ctx, N3RegionSumV2 sum,
    N3RegionEntityV2 entity, uint64_t install, const uint64_t **out) {
    return n3_region_v2_read(ctx, sum.extent, entity, install, out);
}
/* 仅对已校验的目标页调用。返回 N3_OK 或故障种类，不填故障位点。 */
static inline uint32_t n3_region_v2_backup(const N3RegionContextV2 *ctx, size_t column, size_t number) {
    return ctx->callbacks->backup(ctx, column, number);
}
/* 桥返回 N3_OK 或原操作故障种类；若同步子调用已定位故障，桥填故障并返回
   N3_REGION_FAULT，入口直接传回该状态，不把位点改成外层调用。 */
static inline uint32_t n3_region_v2_host(const N3RegionContextV2 *ctx, uint32_t operation, void *operands) {
    return ctx->callbacks->host(ctx, operation, operands);
}
/* 成功时仅可访问 field.width 个字，用完即弃；空范围返回空指针。 */
static inline uint32_t n3_region_v2_write(const N3RegionContextV2 *ctx, N3RegionFieldV2 field,
    N3RegionEntityV2 entity, uint64_t install, uint64_t **out) {
    if (field.kind & N3_REGION_READ_ONLY) return N3_INVALID_LOCATION;
    uint32_t slot;
    const N3RegionPageV2 *page = n3_region_v2_checked(ctx, field, entity, install, &slot);
    if (!page) return N3_INVALID_LOCATION;
    if (!page->dirty) {
        uint32_t status = n3_region_v2_backup(ctx, field.column, slot / 64);
        if (status) return status;
        N3_DESCRIPTOR_LOAD();
        page = &ctx->columns[field.column].pages[slot / 64];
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
    if (ctx->recheck && !n3_region_v2_live(ctx, row.entity)) return 0;
    return n3_region_v2_stamp(ctx, ctx->optional[term], row.entity.slot);
}
#ifdef __cplusplus
}
#endif
#endif
