#include "n3.h"
#include <assert.h>
#include <string.h>
static void command(N3World *world,const char *json){N3Bytes result;assert(n3_v1_command(world,(const uint8_t*)json,strlen(json),&result)==N3_OK);n3_v1_bytes_free(result);}
static void replace_pair(void *called, uint64_t *words, size_t count) {
    assert(count == 2 && words[0] == 19 && words[1] == 23);
    ++*(int *)called;
    words[0] = 91; words[1] = 32;
}
static void typed(void) {
    N3World *world = n3_v1_new();
    uint32_t width = 2;
    N3FrameSchema *schema = n3_v1_frame_schema(&width, 1);
    uint64_t id = n3_v1_frame_open(world, schema), pair[] = {19,23}, out = 77;
    n3_v1_frame_schema_free(schema);
    N3FramePlace old, current;
    assert(n3_v1_frame_init(world,id,0,pair,2,&old) == N3_OK);
    n3_v1_begin(world);
    assert(n3_v1_frame_init(world,id,0,pair,2,&current) == N3_OK);
    assert(n3_v1_frame_load(world,old,&out) == N3_INVALID_LOCATION && out == 77);
    assert(n3_v1_frame_close(world,id) == N3_OK);
    n3_v1_finish(world,1);
    old.offset = 1;
    assert(n3_v1_frame_load(world,old,&out) == N3_OK && out == 23);
    assert(n3_v1_frame_store(world,current,0) == N3_INVALID_LOCATION);
    assert(n3_v1_frame_close(world,id) == N3_OK);
    command(world,"{\"Declare\":[{\"Component\":7},{\"base\":{\"Record\":[[1,\"Word\"],[2,\"Word\"]]},\"extensions\":[]}]}");
    command(world,"\"Spawn\"");
    const char *install = "{\"Install\":[1,7,{\"Record\":{\"1\":{\"Word\":19},\"2\":{\"Word\":23}}}]}";
    command(world,install);
    N3Root root;
    N3FieldSpan *whole, *field;
    assert(n3_v1_component(world,1,7,&root) == N3_OK);
    assert(n3_v1_link_field(world,7,NULL,0,&whole) == N3_OK);
    assert(n3_v1_link_field(world,7,&width,1,&field) == N3_OK);
    int called = 0;
    n3_v1_begin(world);
    assert(n3_v1_with_row_write(world,root,whole,&called,replace_pair) == N3_OK);
    assert(n3_v1_load_word(world,root,field,&out) == N3_OK && out == 32);
    command(world,"{\"Detach\":[1,7]}");
    command(world,install);
    assert(n3_v1_with_row_write(world,root,whole,&called,replace_pair) == N3_INVALID_LOCATION);
    assert(called == 1);
    assert(n3_v1_load_word(world,root,field,&out) == N3_INVALID_LOCATION && out == 32);
    n3_v1_finish(world,1);
    assert(n3_v1_load_word(world,root,field,&out) == N3_OK && out == 23);
    N3Place *base = n3_v1_place_new(), *leaf = n3_v1_place_new();
    assert(n3_v1_bind_root(world,root,base) == N3_OK);
    assert(n3_v1_project_field(world,base,2,leaf) == N3_OK);
    assert(n3_v1_project_field(world,base,9,leaf) == N3_INVALID_LOCATION);
    assert(n3_v1_place_load(world,leaf,&out) == N3_OK && out == 23);
    command(world,"{\"Declare\":[{\"Resource\":8},{\"base\":{\"Array\":\"Word\"},\"extensions\":[]}]}");
    command(world,"{\"Resource\":[8,{\"Array\":[{\"Word\":41}]}]}");
    N3Root array = {0,0,8,N3_RESOURCE};
    assert(n3_v1_bind_root(world,array,base) == N3_OK);
    assert(n3_v1_project_index(world,base,0,leaf) == N3_OK);
    n3_v1_begin(world);
    assert(n3_v1_place_store(world,leaf,43) == N3_OK);
    command(world,"{\"Edit\":[{\"root\":{\"Resource\":8},\"path\":[]},{\"Erase\":0}]}");
    command(world,"{\"Edit\":[{\"root\":{\"Resource\":8},\"path\":[]},{\"Insert\":[0,{\"Word\":41}]}]}");
    assert(n3_v1_place_load(world,leaf,&out) == N3_INVALID_LOCATION && out == 23);
    assert(n3_v1_place_store(world,leaf,45) == N3_INVALID_LOCATION);
    n3_v1_finish(world,1);
    assert(n3_v1_place_load(world,leaf,&out) == N3_OK && out == 41);
    n3_v1_place_free(leaf); n3_v1_place_free(base);
    n3_v1_field_free(field); n3_v1_field_free(whole); n3_v1_free(world);
}
int main(void){typed();N3World *world=n3_v1_new();command(world,"{\"Declare\":[{\"Resource\":7},{\"base\":\"Word\",\"extensions\":[]}]}");command(world,"{\"Resource\":[7,{\"Word\":42}]}");N3Root root={0,0,7,N3_RESOURCE};uint64_t *words;n3_v1_begin(world);assert(n3_v1_words(world,root,0,0,&words)==N3_OK);n3_store(words,0,99);n3_v1_finish(world,1);assert(n3_v1_words(world,root,0,0,&words)==N3_OK);assert(n3_load(words,0)==42);N3Bytes sentinel={0,77};char invalid[]="{\"Place\":{\"Component\":[1,2,3]}}";assert(n3_v1_command(world,(const uint8_t*)invalid,strlen(invalid),&sentinel)==N3_INVALID_LOCATION);assert(!sentinel.data && sentinel.len==77);n3_v1_free(world);return 0;}
