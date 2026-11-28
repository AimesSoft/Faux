#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <mach/mach_time.h>

extern int joined(int32_t *), split(int32_t *);
int main(int argc, char **argv) {
    if(argc!=3) return 1;
    int count=atoi(argv[1]), order=atoi(argv[2]), repeats=3000000/count;
    mach_timebase_info_data_t scale;
    mach_timebase_info(&scale);
    for(int phase=-2;phase<4;phase++) {
        int variant=((phase&3)==1 || (phase&3)==2)^order;
        int (*fn)(int32_t*)=variant?split:joined;
        int64_t checksum=0;
        uint64_t start=mach_absolute_time();
        for(int index=0;index<repeats;index++) {
            int32_t frame[]={0,count,count,index%17+1};
            if(fn(frame) || frame[2]) abort();
            checksum+=frame[3];
        }
        double ns=(mach_absolute_time()-start)*(double)scale.numer/scale.denom/repeats;
        if(phase>=0) printf("%d %.6f %lld\n",variant,ns,checksum);
    }
}
