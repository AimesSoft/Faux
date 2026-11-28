"""将裁判用例的执行形切片生成为本机 C 或 WGSL，逐位比较全部结果。"""
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

root=Path(__file__).resolve().parent
mode=sys.argv[1]
def operand(value):
    return {'row.durability':'value','registry.durability':'limit'}.get(value,value)

def emit(block,destination):
    statements,result=block;lines=[]
    for op,target,*rest in statements:
        declaration=('var '+target+':i32') if mode=='wgsl' else 'int '+target
        if op=='if':
            condition,yes,no=rest
            lines.extend([declaration+';',f'if ({condition}!=0) {{',emit(yes,target),'} else {',emit(no,target),'}'])
        else:
            operator,left,right,site=rest;left,right=map(operand,(left,right))
            if operator=='Gt': expr=f'i32({left}>{right})' if mode=='wgsl' else f'({left}>{right})'
            elif operator=='Min':expr=f'select({right},{left},{left}<{right})' if mode=='wgsl' else f'({left}<{right}?{left}:{right})'
            elif operator in ('Add','Sub'):
                sign={'Add':'+','Sub':'-'}[operator]
                expr=f'bitcast<i32>(bitcast<u32>({left}){sign}bitcast<u32>({right}))' if mode=='wgsl' else f'(int)((unsigned){left}{sign}(unsigned){right})'
            elif operator=='Div':
                lines.extend([declaration+';',f'if ({right}==0 || ({left}==(-2147483647-1) && {right}==(-1))) {{ failed=1; {target}=0; }} else {{ {target}={left}/{right}; }}']);continue
            else:raise ValueError('未知算术指令：'+operator)
            lines.append(f'{declaration}={expr};')
            if operator in ('Add','Sub'):
                check=f'(({left}^{target})&({right}^{target}))' if operator=='Add' else f'(({left}^{right})&({left}^{target}))'
                lines.append(f'if ({check}<0) {{ failed=1; }}')
    return '\n'.join([*lines,f'{destination}={operand(result)};'])

for path in sorted((root/'cases').glob('*.case')) if __name__=='__main__' else ():
    case=json.loads(path.read_text()); count=len(case['values']);body=emit(case['ir'],'result');pack=lambda values:struct.pack('<'+'i'*len(values),*values)
    expected=pack([word for value in case['expected'] for word in [value,0]])
    if mode=='wgsl':
        import wgpu
        from wgpu.utils.compute import compute_with_buffers
        shader='''@group(0) @binding(0) var<storage,read> values:array<i32>; @group(0) @binding(1) var<storage,read> limits:array<i32>;
@group(0) @binding(2) var<storage,read_write> output:array<vec2<i32>>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>){let row=id.x;if row>=arrayLength(&values){return;}let value=values[row];let limit=limits[row];var failed:i32=0;var result:i32;'''+body+'output[row]=vec2(result,failed);}'
        inputs={0:pack(case['values']),1:pack(case['limits'])}
        if 'powers' in case:
            inputs[3]=pack(case['powers']);shader='@group(0) @binding(3) var<storage,read> powers:array<i32>;'+shader.replace('var failed:', 'let power=powers[row];var failed:')
        data=bytes(compute_with_buffers(inputs,{2:count*8},shader,n=((count+63)//64,1,1))[2]);device=wgpu.utils.get_default_device().adapter.info['device']
    elif mode=='cpu':
        source='#include <stdio.h>\nint main(void){int value,limit,power;while(scanf("%d %d %d",&value,&limit,&power)==3){int result,failed=0;'+body+'int output[]={result,failed};fwrite(output,4,2,stdout);}return 0;}'
        with tempfile.TemporaryDirectory(dir='/tmp',prefix='batchlab-') as folder:
            binary=Path(folder)/'run';subprocess.run([sys.argv[2],'-O3','-x','c','-','-o',binary],input=source,text=True,check=True)
            data=subprocess.check_output([binary],input=''.join(f'{value} {limit} {power}\n' for value,limit,power in zip(case['values'],case['limits'],case.get('powers',[0]*count))).encode());device=sys.platform
    else:raise ValueError('未知后端')
    assert data==expected,(path.name,'结果与执行形裁判不同');print(json.dumps(dict(case=path.stem,rows=count,device=device,sha256=hashlib.sha256(data).hexdigest())))
