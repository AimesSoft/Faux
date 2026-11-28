import json
import os
import re
import subprocess
import sys
from pathlib import Path

from c19 import CASES, DATA, MAC, SIG, WORK, generate
from c19_catalog import compile_object
from c19_pack import pack


def assemble():
    records=pack()['images']; output=WORK/'game-roots'; fixture=(DATA/'image.ll').read_text(); mapping=json.loads((DATA/'map.json').read_text()); game=json.loads((output/'map.json').read_text())
    assert all(mapping[key]==game[key] for key in mapping.keys() & game.keys())
    def definition(symbol,text):return re.search(rf'define i32 @region{symbol}\([^\n]+\) \{{\n.*?\n\}}',text,re.S)[0]
    modes=['ideal']; labels={}
    for cap in (110,125,150,200):
        fits=[(len(value['selected']),key) for key,value in records.items() if key!='sealed' and value['text']*100<=records['sealed']['text']*cap]
        if fits:
            mode=max(fits)[1]; labels[cap]=mode
            if mode not in modes:modes.append(mode)
    for mode in modes:
        module=(output/(('sealed' if mode=='ideal' else mode)+'.ll')).read_text()+'\n'
        if mode=='ideal':
            module+='declare i64 @patch(ptr)\n'
            for case in CASES:
                text=generate(case,'ideal');alt=re.search(r'define internal i32 @measured\(.*?\n\}',text,re.S)[0]; code=re.search(r'@code = internal constant [^\n]+',text)[0]; module+=(alt.replace('internal i32 @measured','i32 @alt_'+case)+'\n'+code+'\n').replace('@code','@code_'+case)
        module+='declare i64 @stamp()\n@duration = external global i64\n@visits = external global i64\n@active = external global i32\n'
        for key in mapping.keys()-game.keys():module+=definition(mapping[key][0],fixture)+'\n'
        for case,(name,_,kind) in CASES.items():
            symbol='region'+str(mapping[name][0]);module=module.replace('define i32 @'+symbol+'(', 'define internal i32 @sealed_'+case+'(',1)
            module+=f'''define i32 @{symbol}({SIG}) noinline {{
  %kind = load i32,ptr @active
  %on = icmp eq i32 %kind,{kind}
  br i1 %on,label %clock,label %direct
direct:
  %native = call i32 @sealed_{case}({SIG})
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
        obj=output/('clock-'+mode+'.o');compile_object(module,obj);lib=output/('clock-'+mode+'.dylib'); subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),obj,'c19.c','c19_select.c','-o',lib],check=True)
        for case in CASES:
            link=WORK/case/('clock-'+mode+'.dylib'); link.unlink(missing_ok=True); link.symlink_to(lib)
    return labels


if __name__=='__main__':print(json.dumps(assemble()))
