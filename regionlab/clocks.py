import json
import subprocess
from pathlib import Path

from census import LLVM
from variants import MODES


def instrument(source, output, product, name):
    output.mkdir(parents=True,exist_ok=True)
    number=json.loads((Path('products')/product/'map.json').read_text())[name][0]
    signature=', '.join(f'ptr %a{index}' for index in range(6))
    wrapper=f'''declare i64 @region_clock()
@duration = global i64 0
@visits = global i64 0
define i32 @region{number}({signature}) noinline {{
  %start = call i64 @region_clock()
  %status = call i32 @measured({signature})
  %end = call i64 @region_clock()
  %interval = sub i64 %end, %start
  store i64 %interval, ptr @duration
  %old = load i64, ptr @visits
  %count = add i64 %old, 1
  store i64 %count, ptr @visits
  ret i32 %status
}}
'''
    for mode in MODES:
        original=(source/(mode+'.ll')).read_text()
        target=f'define i32 @region{number}('
        assert original.count(target)==1
        module=original.replace(target,'define internal i32 @measured(')+'\n'+wrapper
        subprocess.run([LLVM/'opt','-passes=default<O3>','-mcpu=apple-m5','-mtriple=arm64-apple-darwin','-o',output/'code.bc'],input=module,text=True,check=True)
        subprocess.run([LLVM/'llc','-mcpu=apple-m5','-filetype=obj',output/'code.bc','-o',output/'code.o'],check=True)
        subprocess.run(['xcrun','clang','-O3','-dynamiclib','clock.c',output/'code.o','-o',output/(mode+'.dylib')],check=True)
