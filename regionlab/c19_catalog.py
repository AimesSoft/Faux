import json
import re
import subprocess
import sys
from pathlib import Path

from c19 import CASES, DATA, LLVM, MAC, SIG, WORK, generate
from split import reachable, targets

LEVELS=[10,25,50,100]


def compile_object(text, path):
    triple='arm64-apple-darwin' if MAC else 'x86_64-linux-gnu'
    bc=path.with_suffix('.bc')
    subprocess.run([LLVM/'opt','-passes=default<O3>','-mtriple='+triple,'-o',bc],input=text,text=True,check=True)
    subprocess.run([LLVM/'llc','-mcpu='+('apple-m5' if MAC else 'alderlake'),'-relocation-model=pic','-filetype=obj',bc,'-o',path],check=True)
    header=subprocess.check_output([LLVM/'llvm-objdump','-h',path],text=True)
    return int(re.search(r'(?:__text|\.text)\s+([0-9a-f]+)',header)[1],16)


def catalog(case, variant='plain'):
    name,key,_=CASES[case]; number,steps=json.loads((DATA/'map.json').read_text())[name]; pcs=reachable(steps)
    image=(DATA/'image.ll').read_text(); defs=re.findall(r'^define i32 @(region\d+)\([^\n]+',image,re.M)
    decl=''.join(f'declare i32 @{symbol}({SIG})\n' for symbol in defs if symbol!='region'+str(number))
    body=re.search(rf'(define i32 @region{number}\([^\n]+\) \{{\n(.*?)\n\}})',image,re.S)
    folder=WORK/case;folder.mkdir(parents=True,exist_ok=True)
    base=compile_object(decl+body[1],folder/'sealed-alone.o')
    blocks={int(key):text.strip() for key,text in re.findall(r'^b(\d+):\n(.*?)(?=^b\d+:\n|\Z)',body[2],re.M|re.S)}
    primary={pc:index+1 for index,pc in enumerate(pcs)}; owners={label:pc for pc,label in primary.items()}
    for pc,label in primary.items():
        pending=targets(blocks[label]);
        while pending:
            dest=pending.pop()
            if dest not in owners:owners[dest]=pc;pending.extend(targets(blocks[dest]))
    init='';offset=6
    for var,count in re.findall(r'(%v\d+) = alloca i64(?:, i64 (\d+))?',blocks[0]):
        init+=f'  {var} = getelementptr i64,ptr %frame,i64 {offset}\n';offset+=int(count or 1)
    for index in range(6):init+=f'  %addr{index} = getelementptr i64,ptr %frame,i64 {index}\n  %a{index} = load ptr,ptr %addr{index}\n'
    activation=offset-1
    assert re.search(r'(%v\d+) = alloca i64, i64 1\b',blocks[0])
    extra=',ptr %meter,ptr %ctx,ptr %bridge,ptr %activation'
    def extend(text,fragment):
        if variant=='plain':return text
        text=text.replace('ptr %frame,ptr %args)', 'ptr %frame,ptr %args'+extra+')')
        for index,var in [(0,'%ctx'),(1,'%meter'),(3,'%bridge')]:
            pat=f'%a{index} = load ptr,ptr %addr{index}' if fragment else f'%host{index} = load ptr, ptr %host{index}p'
            text=text.replace(pat,pat.split(' =')[0]+' = getelementptr i8, ptr '+var+', i64 0')
        if variant=='fact' and fragment:
            text=text.replace(f'getelementptr i64,ptr %frame,i64 {activation}\n', 'getelementptr i8,ptr %activation,i64 0\n')
        return text
    chunks=[]
    for start in range(0,len(pcs),12):
        window=pcs[start:start+12]; group={label for label,pc in owners.items() if pc in window}
        exits={dest for label in group for dest in targets(blocks[label]) if dest not in group}
        text=f'define i32 @frag{start}(ptr %frame,ptr %args) {{\nentry:\n'+init+f'  br label %b{start+1}\n'
        text+=''.join(f'b{label}:\n  {blocks[label]}\n' for label in sorted(group))+''.join(f'b{dest}:\n  ret i32 {dest+15}\n' for dest in sorted(exits))+'}\n'
        path=folder/f'{variant}-frag{start}.o'; size=compile_object(decl+extend(text,True),path)
        chunks.append((len(window)/size,start,size,path,any(json.loads(steps[pc][0]['node'])[1]==key for pc in window)))
    info={}
    for limit in LEVELS if variant=='plain' else [50]:
        available=base*limit//100; used=0; chosen=[];objects=[];text=generate(case,'whole');tables=text.index('@steps = internal constant');prefix,table=text[:tables],text[tables:]; entries=list(re.finditer(r'ptr @handler\d+,ptr @args\d+',table)); edits=[]
        for _,start,size,path,contains in sorted(chunks,key=lambda row:(-row[0],row[1])):
            if variant=='plain' and used+size>available:continue
            if variant!='plain' and start not in json.loads((WORK/'plain.json').read_text())[case]['50']['selected']:continue
            used+=size;chosen.append(start);objects.append(path)
            if not contains:
                entry=entries[start];edits.append((entry.start(),entry.end(),f'ptr @frag{start},ptr null'));prefix+=f'declare i32 @frag{start}(ptr,ptr)\n'
        for left,right,repl in sorted(edits,reverse=True):table=table[:left]+repl+table[right:]
        module=extend(prefix+table,False)
        if variant!='plain':
            module=re.sub(r'(declare i32 @frag\d+\(ptr,ptr)\)',r'\1,ptr,ptr,ptr,ptr)',module)
            module=module.replace('declare i32 @interpret(ptr,ptr)','declare i32 @interpret_ext(ptr,ptr,ptr,ptr,ptr,ptr)').replace('%status = call i32 @interpret(ptr %frame,ptr @steps)',f'%invariant = getelementptr i64,ptr %frame,i64 {activation}\n  %status = call i32 @interpret_ext(ptr %frame,ptr @steps,ptr %a1,ptr %a0,ptr %a3,ptr %invariant)')
        label=f'cap{limit}' if variant=='plain' else variant
        obj=folder/f'{label}.o';compile_object(module,obj)
        subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),obj,*objects,'c19.c','-o',folder/f'{label}.dylib'],check=True)
        info[limit]=dict(base=base,extra=used,selected=chosen,enabled=len(edits))
    return info


if __name__=='__main__':
    variant=sys.argv[1] if len(sys.argv)>1 else 'plain'
    result=json.dumps({case:catalog(case,variant) for case in CASES},indent=2)
    (WORK/(variant+'.json')).write_text(result);print(result)
