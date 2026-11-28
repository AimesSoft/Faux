import json
import re
import subprocess
from c19 import CASES, LLVM, MAC, SIG, WORK
from c19_catalog import compile_object


def make():
    folder=WORK/'game-roots'; whole=(folder/'whole.ll').read_text(); original=(folder/'image.ll').read_text(); assert whole.startswith(original)
    extra=whole[len(original):]; signature=''.join(f'declare i32 {name}({SIG})\n' for name in sorted(set(re.findall(r'@region\d+\b',extra))))
    main=folder/'compact-extra'; bc=main.with_suffix('.bc');obj=main.with_suffix('.o');triple='arm64-apple-darwin' if MAC else 'x86_64-linux-gnu';target='apple-m5' if MAC else 'alderlake'
    extra=re.sub(r'^(define .*?\)) \{',r'\1 minsize optsize {',extra,flags=re.M)
    subprocess.run([LLVM/'opt','-passes=default<O2>,mergefunc','-mtriple='+triple,'-o',bc],input=signature+extra,text=True,check=True)
    subprocess.run([LLVM/'llc','-mcpu='+target,'-relocation-model=pic','-filetype=obj',bc,'-o',obj],check=True)
    for timed in (False,True):
        base=folder/'sealed.o';library=folder/'compact.dylib'
        if timed:
            from c19 import DATA
            fixture=(DATA/'image.ll').read_text(); mapping=json.loads((DATA/'map.json').read_text());game=json.loads((folder/'map.json').read_text()); source=original+'\n'
            for key in mapping.keys()-game.keys():
                source+=re.search(rf'define i32 @region{mapping[key][0]}\([^\n]+\) \{{\n.*?\n\}}',fixture,re.S)[0]+'\n'
            source+='declare i64 @stamp()\n@duration = external global i64\n@visits = external global i64\n@active = external global i32\n'
            for case,(name,_,kind) in CASES.items():
                symbol='region'+str(mapping[name][0]); source=source.replace('define i32 @'+symbol+'(','define internal i32 @base_'+case+'(',1)
                source+=f'''declare i32 @alt_{case}({SIG})
define i32 @{symbol}({SIG}) noinline {{
  %kind = load i32,ptr @active
  %on = icmp eq i32 %kind,{kind}
  br i1 %on,label %clock,label %direct
direct:
  %native = call i32 @base_{case}({SIG})
  ret i32 %native
clock:
  %before = call i64 @stamp()
  %result = call i32 @alt_{case}({SIG})
  %after = call i64 @stamp()
  %elapsed = sub i64 %after,%before
  store i64 %elapsed,ptr @duration
  %count = load i64,ptr @visits
  %next = add i64 %count,1
  store i64 %next,ptr @visits
  ret i32 %result
}}
'''
            base=folder/'clock-compact-base.o';compile_object(source,base);library=folder/'clock-compact.dylib'
        subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),base,obj,'c19.c',*(['c19_select.c'] if timed else []),'-o',library],check=True)
        if not timed:
            header=subprocess.check_output([LLVM/'llvm-objdump','-h',library],text=True);sizes=dict(text=int(re.search(r'(?:__text|\.text)\s+([\da-f]+)',header)[1],16),file=library.stat().st_size)
        else:
            for case in CASES:
                link=WORK/case/library.name;link.unlink(missing_ok=True);link.symlink_to(library)
    return sizes


if __name__=='__main__':print(json.dumps(make()))
