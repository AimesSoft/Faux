#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct { int32_t value; uint32_t fault; } Result;
enum { Increment, Cap };
static unsigned char code[] = {Increment, Cap};

static inline void increment(Result *result) {
    result->fault = result->value == INT32_MAX;
    result->value = (int32_t)((uint32_t)result->value + 1);
}
static inline void cap(Result *result, int32_t limit) {
    if (limit < result->value) result->value = limit;
}

#define KERNEL(name) __attribute__((noinline)) static void name(size_t count, const int32_t *restrict input, const int32_t *restrict limits, Result *restrict out, const unsigned char *ops, size_t length)
KERNEL(native) {
    for (size_t row=0;row<count;row++) {
        Result value = {input[row],0}; increment(&value); cap(&value,limits[row]); out[row]=value;
    }
}
KERNEL(rows) {
    for (size_t row=0;row<count;row++) {
        Result value={input[row],0};
        for (size_t pc=0;pc<length;pc++) switch(ops[pc]) {
            case Increment: increment(&value); break;
            case Cap: cap(&value,limits[row]); break;
        }
        out[row]=value;
    }
}
KERNEL(columns) {
    for (size_t start=0;start<count;start+=256) {
        size_t end=start+256<count?start+256:count;
        for (size_t row=start;row<end;row++) out[row]=(Result){input[row],0};
        for (size_t pc=0;pc<length;pc++) switch(ops[pc]) {
            case Increment: for(size_t row=start;row<end;row++) increment(&out[row]); break;
            case Cap: for(size_t row=start;row<end;row++) cap(&out[row],limits[row]); break;
        }
    }
}
static double now(void) { struct timespec stamp; clock_gettime(CLOCK_MONOTONIC,&stamp); return stamp.tv_sec*1e9+stamp.tv_nsec; }
int main(int argc, char **argv) {
    if(argc!=2 || strlen(argv[1])!=2) return 1;
    for(int index=0;index<2;index++) code[index]=(unsigned char)(argv[1][index]-'0');
    printf("rows,trial,native_ns,row_ns,column_ns\n");
    for(size_t count=100;count<=1000000;count*=10) {
        int32_t *input=malloc(count*4), *limits=malloc(count*4); Result *out=malloc(count*sizeof(Result));
        for(size_t row=0;row<count;row++) {input[row]=row%113-50;limits[row]=row%73-25;}
        void (*kernels[])(size_t,const int32_t*,const int32_t*,Result*,const unsigned char*,size_t)={native,rows,columns};
        for(int trial=-1;trial<11;trial++) {
            double times[3]; size_t repeat=1+1000000/count;
            for(int order=0;order<3;order++) {
                int mode=(trial+1+order)%3; double start=now();
                for(size_t iter=0;iter<repeat;iter++) {
                    kernels[mode](count,input,limits,out,code,2); __asm__ volatile("" ::: "memory");
                }
                times[mode]=(now()-start)/repeat;
                for(size_t row=0;row<count;row++) if(out[row].fault || out[row].value!=(input[row]+1<limits[row]?input[row]+1:limits[row])) {fputs("结果不一致\n",stderr);return 2;}
            }
            if(trial>=0) printf("%zu,%d,%.1f,%.1f,%.1f\n",count,trial,times[0],times[1],times[2]);
        }
        free(out);free(limits);free(input);
    }
}
