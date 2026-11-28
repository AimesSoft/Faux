import json
import os
import platform
import re
import subprocess
import sys
from pathlib import Path

from split import reachable, targets

ROOTS = ['tidegarden.currents::drift','tidegarden.currents::advance_tide','tidegarden.production::absorb','tidegarden.weather::shelter_at','tidegarden.rays::nearest_mote','tidegarden.commands::harvest']
ROOTS += ['lab::prepare','lab::shelter','lab::nearest']
CASES = dict(zip(('drift','advance_tide','absorb','shelter_at','nearest_mote','harvest'),zip(ROOTS,('e117','e96','e89','e9','e40','e210'),(1,5,2,3,0,4))))
WORK = Path(os.environ.get('C19_WORK','/tmp/regionlab-c19'))
DATA = Path(os.environ.get('C19_DATA','products/fixture'))
MAC = platform.system()=='Darwin'
LLVM = Path('/opt/homebrew/opt/llvm/bin' if MAC else '/usr/lib/llvm-21/bin')
SIG = ', '.join(f'ptr %a{index}' for index in range(6))


def generate(case, mode):
    name,key,_ = CASES[case]
    number,steps = json.loads((DATA/'map.json').read_text())[name]
    module = (DATA/'image.ll').read_text()
    match = re.search(rf'define i32 @region{number}\([^\n]+\) \{{\n(.*?)\n\}}', module,re.S)
    blocks = {int(key): body.strip() for key,body in re.findall(r'^b(\d+):\n(.*?)(?=^b\d+:\n|\Z)',match[1],re.M|re.S)}
    pcs = reachable(steps)
    primary = {pc:index+1 for index,pc in enumerate(pcs)}
    owners = {label:pc for pc,label in primary.items()}
    for pc,label in primary.items():
        pending = targets(blocks[label])
        while pending:
            dest = pending.pop()
            if dest not in owners:
                owners[dest]=pc
                pending.extend(targets(blocks[dest]))
    pc, = [pc for pc in pcs if json.loads(steps[pc][0]['node'])[1]==key and isinstance(steps[pc][1],dict) and set(steps[pc][1]) & {'Int','Call','Read'}]
    label=primary[pc]; op=steps[pc][1]; value=1
    if 'Int' in op:
        value=op['Int'][1]+1
        blocks[label]=re.sub(r'store i64 -?\d+, ptr',r'%patched = call i64 @patch(ptr @code)\n  store i64 %patched, ptr',blocks[label],count=1)
    else:
        lookup=(r'call i32 @region\d+\(ptr %a0, ptr %a1, ptr %a2, ptr %a3, ptr (%v\d+),' if 'Call' in op else r'i64 0, ptr (%v\d+), ptr %v\d+\)')
        where,dst=next((where,found[1]) for where,text in blocks.items() if owners.get(where)==pc and (found:=re.search(lookup,text)))
        success=targets(blocks[where])[0]
        blocks[success]=f'%patched = call i64 @patch(ptr @code)\n  store i64 %patched, ptr {dst}\n  '+blocks[success]
    appendix=f'@code = internal constant [3 x i8] [i8 1,i8 {value},i8 0]\ndeclare i64 @patch(ptr)\n'
    if mode=='ideal':
        body='\n'.join(f'b{label}:\n  {text}' for label,text in blocks.items())
    else:
        offsets={}; size=6
        for var,count in re.findall(r'(%v\d+) = alloca i64(?:, i64 (\d+))?',blocks[0]):
            offsets[var]=size; size+=int(count or 1)
        handlers={}; records=[]
        for pc in pcs:
            labels=[label for label in blocks if owners.get(label)==pc]; args=[]; setup=[]; names={}; locals_={}
            def param(kind, val):
                index=len(args);args.append(f'i64 {val}');setup.extend([f'%arg{index} = getelementptr i64, ptr %args, i64 {index}',f'%word{index} = load i64, ptr %arg{index}']);return f'%word{index}'
            def variable(m):
                var=m[0]
                if var in locals_:return locals_[var]
                if var in offsets:
                    address=param('offset',offsets[var]); out=f'%slot{len(locals_)}';setup.append(f'{out} = getelementptr i64, ptr %frame, i64 {address}')
                elif var.startswith('%a'):
                    out=f'%host{var[2:]}';setup.extend([f'{out}p = getelementptr i64, ptr %frame, i64 {var[2:]}',f'{out} = load ptr, ptr {out}p'])
                else:return names.setdefault(var,f'%tmp{len(names)}')
                locals_[var]=out;return out
            exits={}; parts=[]
            def jump(m):
                dest=int(m[1]);return '%block'+str(labels.index(dest)) if dest in labels else '%exit'+str(exits.setdefault(dest,len(exits)))
            for index,label in enumerate(labels):
                text=re.sub(r'%[av]\d+\b',variable,blocks[label]);text=re.sub(r'%b(\d+)\b',jump,text)
                text=re.sub(r'\bi64 (-?\d+)(?=[,)])',lambda m:'i64 '+param('constant',m[1]),text)
                parts.append(f'block{index}:\n  '+text)
            for dest,index in exits.items():
                arg=param('pc',dest+15);parts.append(f'exit{index}:\n  %next{index} = trunc i64 {arg} to i32\n  ret i32 %next{index}')
            text='entry:\n  '+'\n  '.join(setup+['br label %block0'])+'\n'+'\n'.join(parts)
            index=handlers.setdefault(text,len(handlers));records.append(f'{{ptr,ptr}} {{ptr @handler{index},ptr @args{pc}}}');appendix+=f'@args{pc} = private constant [{len(args)} x i64] ['+', '.join(args)+']\n'
        appendix+=''.join(f'define internal i32 @handler{index}(ptr %frame,ptr %args) {{\n{text}\n}}\n' for text,index in handlers.items())
        appendix+='declare i32 @interpret(ptr,ptr)\n@steps = internal constant ['+str(len(records))+' x {ptr,ptr}] ['+', '.join(records)+']\n'
        body=f'entry:\n  %frame = alloca i64,i64 {size}\n'+''.join(f'  %addr{i} = getelementptr i64,ptr %frame,i64 {i}\n  store ptr %a{i},ptr %addr{i}\n' for i in range(6))+'  %status = call i32 @interpret(ptr %frame,ptr @steps)\n  ret i32 %status'
        init=re.sub(r'(%v\d+) = alloca i64(?:, i64 \d+)?',lambda match:f'{match[1]} = getelementptr i64, ptr %frame, i64 {offsets[match[1]]}',blocks[0]).removesuffix('br label %b1')
        body=body.replace('  %status =',init+'  %status =')
    wrapper=f'''declare i64 @stamp()
@duration = external global i64
@visits = external global i64
define i32 @region{number}({SIG}) noinline {{
  %before = call i64 @stamp()
  %status = call i32 @measured({SIG})
  %after = call i64 @stamp()
  %delta = sub i64 %after,%before
  store i64 %delta,ptr @duration
  %count = load i64,ptr @visits
  %next = add i64 %count,1
  store i64 %next,ptr @visits
  ret i32 %status
}}
'''
    return module[:match.start()]+f'define internal i32 @measured({SIG}) {{\n{body}\n}}'+module[match.end():]+'\n'+appendix+wrapper


def build(case,mode):
    folder=WORK/case;folder.mkdir(parents=True,exist_ok=True); stem=folder/mode
    stem.with_suffix('.ll').write_text(generate(case,mode))
    triple='arm64-apple-darwin' if MAC else 'x86_64-linux-gnu'
    subprocess.run([LLVM/'opt','-passes=default<O3>','-mtriple='+triple,stem.with_suffix('.ll'),'-o',stem.with_suffix('.bc')],check=True)
    subprocess.run([LLVM/'llc','-mcpu='+('apple-m5' if MAC else 'alderlake'),'-relocation-model=pic','-filetype=obj',stem.with_suffix('.bc'),'-o',stem.with_suffix('.o')],check=True)
    subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),stem.with_suffix('.o'),'c19.c','-o',stem.with_suffix('.dylib')],check=True)


if __name__=='__main__':
    for case in sys.argv[1:] or CASES:
        for mode in ['ideal','whole']:build(case,mode)
