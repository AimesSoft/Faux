#include <metal_stdlib>
using namespace metal;
kernel void mend(device const int *values, device const int *limits, device int2 *output, uint row [[thread_position_in_grid]]) {
    int value=values[row],next=as_type<int>(as_type<uint>(value)+1u);
    output[row]=int2(next<limits[row]?next:limits[row],value==2147483647);
}
kernel void fix_add(device const long *values, device const long *deltas, device long2 *output, uint row [[thread_position_in_grid]]) {
    long left=values[row],right=deltas[row],value=as_type<long>(as_type<ulong>(left)+as_type<ulong>(right));
    output[row]=long2(value,((left^value)&(right^value))<0);
}
