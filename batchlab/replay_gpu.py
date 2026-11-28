"""批的结果和故障标志来自真实 GPU；故障点与收费序列来自标量重放。"""
from pathlib import Path
import json
import struct
import wgpu
from wgpu.utils.compute import compute_with_buffers
from replay import evaluate,suite

shader='''@group(0) @binding(0) var<storage,read> values:array<i32>;
@group(0) @binding(1) var<storage,read_write> results:array<vec2<i32>>;
@compute @workgroup_size(16) fn main(@builtin(global_invocation_id) id:vec3<u32>){
if id.x>=arrayLength(&values){return;}let value=values[id.x];
if value==2147483647 || value==0 {results[id.x]=vec2(0,1);return;}
results[id.x]=vec2((value+1)/value,0);}'''
def dispatch(values):
    size=len(values);raw=compute_with_buffers({0:struct.pack('<'+'i'*size,*values)},{1:size*8},shader,n=(1,1,1))[1]
    pairs=list(struct.iter_unpack('<ii',raw));return [value for value,_ in pairs],any(flag for _,flag in pairs)

references=[json.loads(line) for line in (Path(__file__).parent/'raw/replay.jsonl').read_text(encoding='utf-8').splitlines()]
for (width,offset,case,values,budget,fuel),reference in zip(suite(),references,strict=True):
    output,fault,charges,restarts=evaluate(values,budget,fuel,width,dispatch)
    result=dict(width=width,offset=offset,case=case,fault=fault,restarts=restarts,output=output,charges=charges)
    assert json.loads(json.dumps(result))==reference,'与执行形裁判的重放记录不同'
print(json.dumps(dict(device=wgpu.utils.get_default_device().adapter.info['device'],matched=len(references))))
