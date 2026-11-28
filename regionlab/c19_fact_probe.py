import json
import random
import subprocess
from pathlib import Path
from statistics import median

from c19 import LLVM, MAC, WORK


def build():
    folder = WORK/'divisor'; folder.mkdir(exist_ok=True)
    source = Path('invariant.ll').read_text(); start = source.index('define internal i32 @iterate'); end = source.index('@loop_slot')
    body = source[start:end].replace('internal i32 @iterate','i32 @kernel')
    first = source[:source.index('define internal i32 @patch')]
    common = first+'@patched = external global ptr\n'
    abi = body.replace('(ptr %frame)', '(ptr %frame, ptr %meter, i32 %initial, i32 %divisor)').replace('  %divisor = load i32, ptr %frame\n','').replace('  %meter = getelementptr i32, ptr %frame, i32 2\n','').replace('  %initial = load i32, ptr %out\n','')
    for mode,kernel in [('raw',body),('regs',abi),('fact',abi.replace('i32 %divisor)', 'i32 range(i32 1009, 1010) %divisor)',1))]:
        obj = folder/(mode+'.o'); triple='arm64-apple-darwin' if MAC else 'x86_64-linux-gnu'
        bc=folder/(mode+'.bc'); subprocess.run([LLVM/'opt','-passes=default<O3>','-mtriple='+triple,'-o',bc],input=common+kernel,text=True,check=True)
        subprocess.run([LLVM/'llc','-mcpu='+('apple-m5' if MAC else 'alderlake'),'-filetype=obj',bc,'-o',obj],check=True)
    return folder


if __name__=='__main__':
    folder=build(); objects=[]
    for mode in ('raw','regs','fact'):
        obj=folder/(mode+'.o'); renamed=folder/(mode+'-named.o'); symbol='_kernel' if MAC else 'kernel'
        subprocess.run([LLVM/'llvm-objcopy','--redefine-sym',symbol+'='+symbol+'_'+mode,obj,renamed],check=True); objects.append(renamed)
    exe=folder/'probe'; subprocess.run(['clang','-O3','c19_divisor.c',*objects,'-o',exe],check=True)
    for count in (10,1000,100000):
        rows=[]
        for repeat in range(9):
            order=list('012');random.Random(71+repeat).shuffle(order)
            rows.append(json.loads(subprocess.check_output([exe,str(count),''.join(order)])))
        delta=[[row[index]-row[index+1] for row in rows] for index in (0,1)]
        print(json.dumps(dict(count=count,raw=rows,saved=[median(values) for values in delta],mad=[median(abs(value-median(values)) for value in values) for values in delta])),flush=True)
