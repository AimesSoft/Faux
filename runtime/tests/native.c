#include "n3.h"
#include <assert.h>
#include <string.h>
static void command(N3World *world,const char *json){N3Bytes result;assert(n3_v1_command(world,(const uint8_t*)json,strlen(json),&result)==N3_OK);n3_v1_bytes_free(result);}
int main(void){N3World *world=n3_v1_new();command(world,"{\"Declare\":[{\"Resource\":7},{\"base\":\"Word\",\"extensions\":[]}]}");command(world,"{\"Resource\":[7,{\"Word\":42}]}");N3Root root={0,0,7,N3_RESOURCE};uint64_t *words;n3_v1_begin(world);assert(n3_v1_words(world,root,0,0,&words)==N3_OK);n3_store(words,0,99);n3_v1_finish(world,1);assert(n3_v1_words(world,root,0,0,&words)==N3_OK);assert(n3_load(words,0)==42);N3Bytes sentinel={0,77};char invalid[]="{\"Place\":{\"Component\":[1,2,3]}}";assert(n3_v1_command(world,(const uint8_t*)invalid,strlen(invalid),&sentinel)==N3_INVALID_LOCATION);assert(!sentinel.data && sentinel.len==77);n3_v1_free(world);return 0;}
