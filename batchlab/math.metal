#include <metal_stdlib>
using namespace metal;
struct Answer {long value;ulong fault;};
ulong magnitude(long value){ulong bits=as_type<ulong>(value);return value<0?0ul-bits:bits;}
Answer fit(ulong value,bool minus,bool over){ulong limit=(1ul<<63)-ulong(!minus);if(over||value>limit)return {0,1};return {as_type<long>(minus?0ul-value:value),0};}
Answer product(long left,long right){ulong a=magnitude(left),b=magnitude(right),mask=0xfffffffful;
    ulong low=(a&mask)*(b&mask),first=(a>>32)*(b&mask)+(low>>32),second=(a&mask)*(b>>32)+(first&mask),hi=(a>>32)*(b>>32)+(first>>32)+(second>>32);
    ulong mid=(hi<<32)|(second&mask);bool minus=(left<0)!=(right<0);ulong rounded=mid+ulong(minus&&(low&mask)!=0);return fit(rounded,minus,(hi>>32)!=0||rounded<mid);}
Answer divide(long left,long right,bool rem){if(!right)return {0,2};ulong numerator=magnitude(left),denominator=magnitude(right),rest=0,quotient=0;bool over=false;
    if(rem)return fit(numerator%denominator,left<0,false);
    for(int bit=95;bit>=0;bit--){rest=(rest<<1)|(bit>=32?((numerator>>(bit-32))&1ul):0ul);bool take=rest>=denominator;if(take)rest-=denominator;over|=(quotient>>63)!=0;quotient=(quotient<<1)|ulong(take);}return fit(quotient,(left<0)!=(right<0),over);}
long sine(uint fraction){uint quadrant=fraction>>30,residue=fraction&0x3fffffffu;long within=quadrant&1?0x40000000u-residue:residue;long angle=(within*6746518852l)>>30,square=product(angle,angle).value,term=angle,total=angle;int divisors[]={6,20,42,72,110};for(int divisor:divisors){term=-product(term,square).value/divisor;total+=term;}return quadrant>=2?-total:total;}
kernel void calculate(device const long2 *pairs,device Answer *output,uint row [[thread_position_in_grid]]){long2 pair=pairs[row];output[5*row]=product(pair.x,pair.y);output[5*row+1]=divide(pair.x,pair.y,false);output[5*row+2]=divide(pair.x,pair.y,true);output[5*row+3]={sine(uint(pair.x)),0};output[5*row+4]={sine(uint(pair.x)+0x40000000u),0};}
