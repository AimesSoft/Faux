alias Word=vec2<u32>;
struct Answer { value:Word, fault:u32 }
fn add(left:Word,right:Word)->Word{let low=left.x+right.x;return Word(low,left.y+right.y+u32(low<left.x));}
fn neg(value:Word)->Word{return add(~value,Word(1u,0u));}
fn negative(value:Word)->bool{return (value.y>>31u)!=0u;}
fn magnitude(value:Word)->Word{return select(value,neg(value),negative(value));}
fn ge(left:Word,right:Word)->bool{return left.y>right.y || (left.y==right.y && left.x>=right.x);}
fn shift(value:Word)->Word{return Word(value.x<<1u,(value.y<<1u)|(value.x>>31u));}
fn signed_value(value:Word,minus:bool,overflow:bool)->Answer{
 let limit=select(Word(0xffffffffu,0x7fffffffu),Word(0u,0x80000000u),minus);
 if overflow || (ge(value,limit)&&any(value!=limit)){return Answer(Word(0u),1u);}return Answer(select(value,neg(value),minus),0u);}
fn product(left:Word,right:Word)->Answer{
 let minus=negative(left)!=negative(right);let digits=magnitude(right);var low=magnitude(left);var high=Word(0u);var bottom=Word(0u);var top=Word(0u);
 for(var bit=0u;bit<64u;bit++){if ((digits[bit/32u]>>(bit%32u))&1u)!=0u {let next=add(bottom,low);top=add(add(top,high),Word(u32(!ge(next,bottom)),0u));bottom=next;}high=shift(high)|Word(low.y>>31u,0u);low=shift(low);}
 let truncated=Word(bottom.y,top.x);let rounded=add(truncated,Word(u32(minus&&bottom.x!=0u),0u));return signed_value(rounded,minus,top.y!=0u||!ge(rounded,truncated));}
fn divide(left:Word,right:Word,remainder_only:bool)->Answer{
 if all(right==Word(0u)){return Answer(Word(0u),2u);}let numerator=magnitude(left);let denominator=magnitude(right);var rem=Word(0u);var quotient=Word(0u);var over=false;
 let offset=select(32i,0i,remainder_only);for(var bit=63i+offset;bit>=0i;bit--){var digit=0u;if bit>=offset {let index=u32(bit-offset);digit=(numerator[index/32u]>>(index%32u))&1u;}
 rem=shift(rem)|Word(digit,0u);let take=ge(rem,denominator);if take {rem=add(rem,neg(denominator));}over=over||(quotient.y>>31u)!=0u;quotient=shift(quotient)|Word(u32(take),0u);}
 if remainder_only{return signed_value(rem,negative(left),false);}return signed_value(quotient,negative(left)!=negative(right),over);}
fn sine(fraction:u32)->Word{let quadrant=fraction>>30u;let residue=fraction&0x3fffffffu;let within=select(residue,0x40000000u-residue,(quadrant&1u)!=0u);
 let angle=product(Word(within<<2u,within>>30u),Word(2451551556u,1u)).value;let square=product(angle,angle).value;var term=angle;var total=angle;
 let divisors=array<u32,5>(6u,20u,42u,72u,110u);for(var index=0u;index<5u;index++){term=divide(neg(product(term,square).value),Word(0u,divisors[index]),false).value;total=add(total,term);}return select(total,neg(total),quadrant>=2u);}
@group(0) @binding(0) var<storage,read> pairs:array<vec4<u32>>;
@group(0) @binding(1) var<storage,read_write> output:array<vec4<u32>>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>){if id.x>=arrayLength(&pairs){return;}let pair=pairs[id.x];let left=pair.xy;let right=pair.zw;
 let answers=array<Answer,5>(product(left,right),divide(left,right,false),divide(left,right,true),Answer(sine(left.x),0u),Answer(sine(left.x+0x40000000u),0u));
 for(var index=0u;index<5u;index++){let answer=answers[index];output[5u*id.x+index]=vec4(answer.value,answer.fault,0u);}}
