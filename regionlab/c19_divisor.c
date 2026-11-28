#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

extern int kernel_raw(int *), kernel_regs(int *,int *,int,int), kernel_fact(int *,int *,int,int);
static const uint8_t code[]={1,0};
static const uint8_t *volatile program=code;
static int interpret_add(int *frame,int value) {
    const uint8_t *pc=program;
    for (;;) switch (*pc++) {
        case 0: frame[3]=value; return 0;
        case 1: if (__builtin_add_overflow(value,1,&value)) return 4; break;
        default: abort();
    }
}
int (*patched)(int *,int)=interpret_add;
static uint64_t now(void) {
    struct timespec time; clock_gettime(CLOCK_MONOTONIC,&time);
    return (uint64_t)time.tv_sec*1000000000+time.tv_nsec;
}
static int (*volatile raw)(int *)=kernel_raw;
static int (*volatile extended[])(int *,int *,int,int)={kernel_regs,kernel_fact};
int main(int argc,char **argv) {
    if(argc!=3) return 1;
    int count=atoi(argv[1]),reps=2000000/count; double elapsed[3]; int64_t reference=-1;
    for(int round=0;round<2;round++) for(int slot=0;slot<3;slot++) {
        int mode=argv[2][slot]-'0'; int64_t sum=0; uint64_t start=now();
        for(int iteration=0;iteration<reps;iteration++) {
            int frame[]={1009,count,count,iteration%17+1};
            int status=mode?extended[mode-1](frame,frame+2,frame[3],frame[0]):raw(frame);
            if(status || frame[2]) abort(); sum+=frame[3];
        }
        elapsed[mode]=(double)(now()-start)/reps;
        if(reference!=-1 && sum!=reference) abort(); reference=sum;
    }
    printf("[%.4f,%.4f,%.4f]\n",elapsed[0],elapsed[1],elapsed[2]);
}
