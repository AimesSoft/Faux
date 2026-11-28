"""按算式合并入口列；只接收输入，在第二遍执行器里校验入口再按查询边界提交。"""
import json
from pathlib import Path
import struct
import sys
import subprocess
import tempfile
from check_cases import emit

mode,variant=sys.argv[1:3];base=Path(__file__).resolve().parent
import functools

@functools.lru_cache(None)
def build_kernel(source):
    binary=Path(folder.name)/(str(len(list(Path(folder.name).iterdir()))))
    subprocess.run([sys.argv[3],'-x','c','-O3','-','-o',binary],input=source.encode(),check=True);return binary

folder=tempfile.TemporaryDirectory(dir='/tmp',prefix='batchlab-') if mode in ('cpu','metal') else None
def evaluate(requests):
    answers=[[] for request in requests]
    for tag in sorted({request[1] for request in requests}):
        selections=[(index,rows) for index,(_,query,rows) in enumerate(requests) if tag==query];rows=[row for _,group in selections for row in group]
        if not rows:continue
        if tag=='shelter':
            body=('result=select(0,power,abs(value-x)+abs(limit-y)<=radius);' if mode=='wgsl' else 'result=abs(value-x)+abs(limit-y)<=radius?power:0;')
        else:body=emit(json.loads((base/'cases'/((variant if tag=='mend' else tag)+'.case')).read_text())['ir'],'result')
        fields=['value','limit','x','y','radius','power'] if tag=='shelter' else ['value','limit']
        pack=lambda values:struct.pack('<'+'i'*len(values),*values)
        if mode=='wgsl':
            import wgpu
            from wgpu.utils.compute import compute_with_buffers
            decl=''.join(f'let {field}=words[{len(fields)}u*row+{index}u];' for index,field in enumerate(fields))
            shader='''@group(0) @binding(0) var<storage,read> words:array<i32>; @group(0) @binding(1) var<storage,read_write> output:array<vec2<i32>>;
    @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>){let row=id.x;if row>=arrayLength(&output){return;}var failed=0;var result:i32;'''+decl+body+'output[row]=vec2(result,failed);}'
            output=bytes(compute_with_buffers({0:b''.join(map(pack,rows))},{1:8*len(rows)},shader,n=((len(rows)+63)//64,1,1))[1]);device=wgpu.utils.get_default_device().adapter.info['device']
        elif mode=='metal':
            source=Path(folder.name)/(tag+'.metal');decl=','.join(f'{field}=words[{len(fields)}*row+{index}]' for index,field in enumerate(fields));source.write_text('#include <metal_stdlib>\nusing namespace metal;kernel void calculate(device const int *words [[buffer(0)]],device int2 *out [[buffer(1)]],uint row [[thread_position_in_grid]]){int '+decl+',result,failed=0;'+body+'out[row]=int2(result,failed);}')
            output=subprocess.check_output([sys.argv[3],source,str(len(fields)*4)],input=b''.join(map(pack,rows)));device='直接 Metal'
        else:
            source='#include <stdio.h>\n#include <stdlib.h>\nint main(void){int words['+str(len(fields))+'];while(fread(words,sizeof words,1,stdin)==1){int '+','.join(f'{field}=words[{index}]' for index,field in enumerate(fields))+',result,failed=0;'+body+';int output[]={result,failed};fwrite(output,sizeof output,1,stdout);}}'
            output=subprocess.check_output([build_kernel(source)],input=b''.join(map(pack,rows)))
            device=sys.platform
        values=[]
        for value,failed in struct.iter_unpack('<ii',output):
            values.append(None if failed else value)
        offset=0
        for index,group in selections:answers[index]=values[offset:offset+len(group)];offset+=len(group)
        assert offset==len(values);print(tag,device,offset,file=sys.stderr)
    return answers

if '--live' in sys.argv:
    for line in sys.stdin:print(json.dumps(evaluate([json.loads(line)])[0]),flush=True)
else:
    requests=[json.loads(line) for line in sys.stdin]
    for request,answer in zip(requests,evaluate(requests)):print(json.dumps([request,answer],separators=(',',':')))
