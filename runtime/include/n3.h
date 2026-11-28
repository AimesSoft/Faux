#ifndef FAUX_N3_V1_H
#define FAUX_N3_V1_H
#include <stddef.h>
#include <stdint.h>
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
