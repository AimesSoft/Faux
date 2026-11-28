import json
import os
import re
import subprocess
from pathlib import Path

from c19 import CASES, DATA, LLVM, MAC, WORK, generate
from c19_catalog import compile_object
from c19_path import build


def supported():
    output = WORK/'game-roots'; output.mkdir(exist_ok=True)
    names = sorted(module['pkg']+'::'+decl['id']['name'] for file in Path('fixture-core').glob('tidegarden.*.json') for module in [json.loads(file.read_text())] for decl in module['decls'] if decl.get('body') and decl['kind'] in ('action','system','task','function'))
    binary=os.environ.get('C19_BIN','/tmp/regionlab-target/release/clocklab'); valid=[]; rejected={}
    for name in names:
        proc=subprocess.run([binary,'fixture-core',output,name],text=True,capture_output=True)
        if proc.returncode:
            error=re.search(r'Err` value: "(.+?)"\n',proc.stderr);assert error,proc.stderr
            rejected[name]=error[1]
        else: valid.append(name)
    subprocess.run([binary,'fixture-core',output,*valid],check=True,stdout=subprocess.DEVNULL)
    return output, valid, rejected


def pack():
    output,valid,rejected=supported(); game=(output/'image.ll').read_text(); mapping=json.loads((output/'map.json').read_text()); fixture=json.loads((DATA/'map.json').read_text())
    remap={fixture[name][0]:value[0] for name,value in mapping.items() if name in fixture}
    def rename(text):return re.sub(r'@region(\d+)\b',lambda match:'@region'+str(remap[int(match[1])]),text)
    result={}; native={}; extra='\ndeclare i64 @patch(ptr)\ndeclare i32 @interpret(ptr,ptr)\n'; records=[]; costs={}
    for case,(name,_,_) in CASES.items():
        build(case); folder=WORK/case
        whole=generate(case,'whole'); module=(folder/'path-table.ll').read_text()
        alt=re.search(r'define internal i32 @measured\(.*?\n\}',module,re.S)[0].replace('internal i32 @measured','i32 @alt_'+case)
        aux=whole[whole.index('@code = internal'):whole.index('@steps = internal')].replace('declare i64 @patch(ptr)','').replace('declare i32 @interpret(ptr,ptr)','')
        base=re.search(r'@steps = internal constant [^\n]+',whole)[0]; table=re.search(r'@steps = internal constant [^\n]+',module)[0]
        def namespace(text):return rename(re.sub(r'@(steps|handler\d+|args\d+|slice\d+|code)\b',rf'@{case}_\1',text))
        extra+=namespace(alt+'\n'+aux)+'\n'; records.append((case,namespace(base),namespace(table)))
        frag=(folder/'path-native.ll').read_text();native[case]=namespace(frag[frag.index('define '):]); costs[case]=len(fixture[name][1])
    ranking=sorted(costs,key=lambda case:(costs[case],case))
    for count in range(-1,len(ranking)+1):
        selected=ranking[:max(0,count)];mode='sealed' if count<0 else 'whole' if not count else 'path' if count==len(ranking) else 'prefix'+str(count)
        text=game
        if mode!='sealed':
            text+=extra
            for case,base,table in records:
                if case in selected:
                    text+=base.replace('internal constant','constant').replace(f'@{case}_steps',f'@{case}_fallback')+'\n'+table+'\n'+native[case]
                else:text+=base+'\n'
        (output/(mode+'.ll')).write_text(text)
        obj=output/(mode+'.o');compile_object(text,obj); dest=output/(mode+'.dylib');subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),obj,*(['c19.c'] if mode!='sealed' else []),'-o',dest],check=True)
        rows=subprocess.check_output([LLVM/'llvm-objdump','-h',dest],text=True);result[mode]=dict(selected=selected,text=int(re.search(r'(?:__text|\.text)\s+([\da-f]+)',rows)[1],16),file=dest.stat().st_size)
    return dict(valid=valid,rejected=rejected,images=result)


if __name__=='__main__':print(json.dumps(pack(),ensure_ascii=False,indent=2))
