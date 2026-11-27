#include <assert.h>
#include <limits.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {int arg, calls, lhs, child, right, done, result;} Logical;
static void *child_frame;
extern void *start_parent(Logical *);
extern void resume(void *), destroy(void *), restore_child(Logical *), restore_parent(Logical *);
int a(Logical *seg) { seg->calls++; return seg->arg; }
void save_left(Logical *seg,int left) { seg->lhs = left; }
void park_child(Logical *seg) { assert(!seg->child); seg->child=1; }
void set_child(void *frame) { child_frame=frame; }
void complete_child(Logical *seg,int value) { assert(seg->child==1); seg->right=value; seg->child=2; }
int left_value(Logical *seg) { return seg->lhs; }
int child_value(Logical *seg) { assert(seg->child==2); return seg->right; }
void finish(Logical *seg,int result,bool overflow) { seg->done=overflow?-1:1; if(!overflow) seg->result=result; }

int main(int argc,char **argv) {
    assert(argc==2);
    Logical seg={.arg=strcmp(argv[1],"overflow")==0?INT_MAX:33};
    if (!strcmp(argv[1],"restore")) {
        char session[16],schema[65],parent[32],child[32];
        if(scanf("%15s %64s %31s %31s %d %d %d", session,schema,parent,child,&seg.arg,&seg.lhs,&seg.calls)!=7 || strcmp(session,"session6") || strcmp(schema,SCHEMA) || strcmp(parent,"parent.after_b") || strcmp(child,"b.after_yield")) return 3;
        seg.child=1;
        restore_child(&seg); restore_parent(&seg);
    } else {
        void *parent=start_parent(&seg);
        assert(!seg.done && seg.child==1 && seg.calls==1);
        if(!strcmp(argv[1],"save")) {
            destroy(child_frame); destroy(parent);
            assert(!seg.done && seg.child==1);
            printf("session6 %s parent.after_b b.after_yield %d %d %d\n",SCHEMA,seg.arg,seg.lhs,seg.calls);
            return 0;
        }
        resume(child_frame); assert(seg.child==2 && !seg.done); resume(parent);
    }
    assert(seg.calls==1 && seg.done==(seg.arg==INT_MAX?-1:1));
    printf("%d %d %d\n",seg.done,seg.result,seg.calls);
}
