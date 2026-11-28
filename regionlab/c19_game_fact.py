import json
import re
import subprocess

from c19 import CASES, DATA, MAC, WORK
from c19_catalog import compile_object
from split import reachable, targets


def facts(case):
    name,patch,_=CASES[case];number,steps=json.loads((DATA/'map.json').read_text())[name];pcs=reachable(steps)
    source=re.search(rf'define i32 @region{number}\([^\n]+\) \{{\n(.*?)\n\}}',(DATA/'image.ll').read_text(),re.S)[1]
    blocks={int(label):text for label,text in re.findall(r'^b(\d+):\n(.*?)(?=^b\d+:\n|\Z)',source,re.S|re.M)}
    graph={label:set(targets(text)) for label,text in blocks.items()}
    def visit(todo,excluded=None):
        seen=set()
        while todo:
            label=todo.pop()
            if label!=excluded and label not in seen:
                seen.add(label);todo.extend(graph[label])
        return seen
    primary={index:pc for index,pc in enumerate(pcs,1)}; owner=dict(primary)
    for label,pc in primary.items():
        pending=list(graph[label])
        while pending:
            child=pending.pop()
            if child not in owner:owner[child]=pc;pending.extend(graph[child])
    candidates=[]
    for store,text in blocks.items():
        for value,slot in re.findall(r'store i64 (-?\d+), ptr (%v\d+)\b',text):
            token=rf'{slot}\b'; refs=[(label,line.strip()) for label,body in blocks.items() for line in body.splitlines() if re.search(token,line)]
            loads=[label for label,line in refs if re.fullmatch(r'%v\d+ = load i64, ptr '+slot,line)]
            if not loads or len(loads)+2!=len(refs):continue
            if not any(line==slot+' = alloca i64' for _,line in refs):continue
            if store in loads or any(label in visit([0],store) for label in loads):continue
            if json.loads(steps[owner[store]][0]['node'])[1]==patch:continue
            hot=[label for label in loads if label in visit(list(graph[label]))]
            if hot:candidates.append((len(hot),int(value),slot,loads))
    return sorted(candidates,reverse=True)


def build(case):
    folder=WORK/case; native=(folder/'path-native.ll').read_text(); module=(folder/'path-table.ll').read_text()
    candidates=facts(case);chosen=candidates[0] if candidates else None;value=chosen[1] if chosen else 0
    extended=',ptr %meter,ptr %ctx,ptr %bridge,ptr %value'
    for mode in ('pathregs','pathfact'):
        frag=native.replace('ptr %frame,ptr %args)', 'ptr %frame,ptr %args'+extended+')'); host=module.replace('ptr %frame,ptr %args)', 'ptr %frame,ptr %args'+extended+')')
        for index,param in [(0,'ctx'),(1,'meter'),(3,'bridge')]:
            frag=frag.replace(f'%a{index} = load ptr,ptr %addr{index}',f'%a{index} = getelementptr i8,ptr %{param},i64 0')
            host=host.replace(f'%host{index} = load ptr, ptr %host{index}p',f'%host{index} = getelementptr i8,ptr %{param},i64 0')
        host=re.sub(r'(declare i32 @slice\d+\(ptr,ptr)\)',r'\1,ptr,ptr,ptr,ptr)',host)
        host=host.replace('declare i32 @interpret(ptr,ptr)','declare i32 @interpret_ext(ptr,ptr,ptr,ptr,ptr,ptr)').replace('%status = call i32 @interpret(ptr %frame,ptr @steps)',f'%status = call i32 @interpret_ext(ptr %frame,ptr @steps,ptr %a1,ptr %a0,ptr %a3,ptr inttoptr (i64 {value} to ptr))')
        if chosen and mode=='pathfact':
            frag,total=re.subn(r'load i64, ptr '+chosen[2]+r'\b','ptrtoint ptr %value to i64',frag);assert total==len(chosen[3])
        obj=folder/(mode+'.o'); other=folder/(mode+'-native.o');compile_object(frag,other);compile_object(host,obj)
        subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),obj,other,'c19.c','-o',folder/(mode+'.dylib')],check=True)
    return chosen


if __name__=='__main__':print(json.dumps({case:build(case) for case in CASES},indent=2))
