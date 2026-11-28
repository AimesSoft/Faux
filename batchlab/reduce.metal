#include <metal_stdlib>
using namespace metal;
constant int radius[]={-1,-1,-1,3,-1};
constant uint power[]={6,1,1,2,9};
kernel void reduce_query(device const int *data,device atomic_uint *result,uint row [[thread_position_in_grid]],uint lane [[thread_index_in_threadgroup]]) {
    threadgroup uint partial[64]; uint count=data[0],value=0;
    if(row<count){
#if MODE == 0
        value=1;
#elif MODE == 1
        value=data[1+row]!=0;
#else
        int kind=data[1+row],dx=data[1+row+count]-16,dy=data[1+row+2*count]-16;
        int distance=(dx<0?-dx:dx)+(dy<0?-dy:dy);value=distance<=radius[kind]?power[kind]:0;
#endif
    }
    partial[lane]=value;threadgroup_barrier(mem_flags::mem_threadgroup);
    for(uint stride=32;stride;stride/=2){if(lane<stride)partial[lane]+=partial[lane+stride];threadgroup_barrier(mem_flags::mem_threadgroup);}
    if(!lane)atomic_fetch_add_explicit(result,partial[0],memory_order_relaxed);
}
