import json
import re
import subprocess

from c19 import CASES,DATA,LLVM,MAC,WORK,generate
from c19_catalog import compile_object


def measure():
    directory=WORK/'vol';directory.mkdir(exist_ok=True)
    original=(DATA/'image.ll').read_text(); catalog=json.loads((WORK/'plain.json').read_text()); result={}
    for limit in [-1,0,10,25,50,100]:
        module=original; parts=[];seen=set()
        if limit>=0:
            module+='\ndeclare i64 @patch(ptr)\ndeclare i32 @interpret(ptr,ptr)\n'
            for case in CASES:
                text=generate(case,'whole');measured=re.search(r'define internal i32 @measured\(.*?\n\}',text,re.S)[0].replace('internal i32 @measured',f'i32 @alt_{case}')
                aux=text[text.index('@code = internal'):text.index('declare i64 @stamp()')];aux=aux.replace('declare i64 @patch(ptr)','').replace('declare i32 @interpret(ptr,ptr)','')
                aux=re.sub(r'@(code|args\d+|handler\d+|steps)\b',rf'@{case}_\1',aux);measured=measured.replace('@steps',f'@{case}_steps');module+='\n'+measured+'\n'
                if limit:
                    for start in catalog[case][str(limit)]['selected']:
                        path=WORK/case/f'plain-frag{start}.bc'
                        if not path.exists():path=WORK/case/f'frag{start}.bc'
                        fragment=subprocess.check_output([LLVM/'llvm-dis',path,'-o','-'],text=True)
                        fragment=re.search(r'define [^\n]+@frag\d+\(.*?\n\}',fragment,re.S)[0];fragment=re.sub(r' #\d+','',fragment);fragment=fragment.replace(f'@frag{start}(',f'@{case}_frag{start}(');module+='\n'+fragment+'\n'
                        entries=list(re.finditer(r'ptr @'+case+r'_handler\d+,ptr @'+case+r'_args\d+',aux));entry=entries[start];parts.append((entry[0],f'ptr @{case}_frag{start},ptr null'))
                for old,new in parts:
                    if old in aux:
                        pc=int(old.split('args')[-1]);name,key,_=CASES[case];steps=json.loads((DATA/'map.json').read_text())[name][1];from split import reachable
                        indices=reachable(steps);offset=indices.index(pc)
                        if all(json.loads(steps[idx][0]['node'])[1]!=key for idx in indices[offset:offset+12]):aux=aux.replace(old+'}',new+'}')
                module+=aux
        obj=directory/f'vol{limit}.o';compile_object(module,obj);out=directory/f'vol{limit}.dylib'
        subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),obj,*(['c19.c'] if limit>=0 else []),'-o',out],check=True)
        header=subprocess.check_output([LLVM/'llvm-objdump','-h',out],text=True)
        sections={}
        for name,size in re.findall(r'^\s*\d+\s+(\S+)\s+([\da-f]+)',header,re.M):
            sections[name]=sections.get(name,0)+int(size,16)
        result[limit]=sections
    return result


if __name__=='__main__':print(json.dumps(measure(),indent=2))
