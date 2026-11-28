import json
import statistics
import subprocess
from pathlib import Path

from census import LLVM
from measure import distribution


def main():
    original = Path('invariant.ll').read_text()
    hot = original.replace('[%next,%back]', '[%mapped,%back]').replace('br i1 %last,label %cold,label %pay','br label %cold')
    hot = hot.replace('pay:\n  %balance','pay:\n  %mapped = load i32,ptr %out\n  %balance')
    direct = hot[hot.index('define internal i32 @iterate'):hot.index('@loop_slot =')].replace('@iterate','@known').replace('call i32 %entry(ptr %frame,i32 %next)','call i32 @patch(ptr %frame,i32 %next)')
    hot = hot.replace('@loop_slot =', direct+'@loop_slot =').replace('call i32 @iterate(ptr %frame)','call i32 @known(ptr %frame)')
    result = {}
    one_open = hot.replace('%entry = load ptr,ptr @loop_slot\n  %status = call i32 %entry(ptr %frame)', '%status = call i32 @iterate(ptr %frame)')
    both_open = hot.replace('call i32 @known(ptr %frame)','call i32 @iterate(ptr %frame)')
    for name, text in [('cold',original),('hot',hot),('hot_leaf',one_open),('hot_outer',both_open)]:
        folder=Path('controls')/name
        folder.mkdir(parents=True,exist_ok=True)
        path=folder/'control.ll'
        path.write_text(text)
        subprocess.run([LLVM/'opt','-passes=default<O3>','-mcpu=apple-m5','-mtriple=arm64-apple-darwin',path,'-o',folder/'control.bc'],check=True)
        subprocess.run([LLVM/'llc','-mcpu=apple-m5','-filetype=obj',folder/'control.bc','-o',folder/'control.o'],check=True)
        subprocess.run(['xcrun','clang','-O3','invariant.c',folder/'control.o','-o',folder/'run'],check=True)
        (folder/'disassembly.txt').write_bytes(subprocess.check_output([LLVM/'llvm-objdump','-d',folder/'control.o']))
        result[name]={}
        for count in [10,1000,100000]:
            rows=[]
            for repeat in range(13):
                output=subprocess.check_output([folder/'run',str(count),str(repeat%2)],text=True)
                records=[line.split() for line in output.splitlines()]
                assert len({checksum for _,_,checksum in records})==1
                rows.append([statistics.mean(float(time) for value,time,_ in records if int(value)==mode) for mode in [0,1]])
            result[name][count]=dict(raw=rows,delta=distribution([other-base for base,other in rows]))
            print(name,count,result[name][count]['delta'],flush=True)
    Path('controls.json').write_text(json.dumps(result,indent=2))


if __name__=='__main__':
    main()
