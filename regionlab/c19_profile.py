import bisect
import collections
import json
import subprocess
import xml.etree.ElementTree as xml

from c19 import CASES,DATA,LLVM,ROOTS,WORK


def profile():
    case='shelter_at';folder=WORK/case; trace=WORK/'shelter.trace';report=WORK/'shelter.xml'
    subprocess.run(['clang','-O3','-dynamiclib',folder/'whole.o','c19.c','c19_profile.c','-o',folder/'profile.dylib'],check=True)
    env=dict(C19_BASE=str(WORK/'load.txt'),REGIONLAB_COUNT='1000',REGIONLAB_KIND='3',REGIONLAB_ROOT='lab::shelter',REGIONLAB_REPS='11',REGIONLAB_ORDER='profile',REGIONLAB_VARIANTS=str(folder))
    subprocess.run(['xcrun','xctrace','record','--template','Time Profiler','--output',trace,*[word for key,val in env.items() for word in ['--env',key+'='+val]],'--launch','--','/tmp/regionlab-target/release/clocklab','fixture-core',DATA,*ROOTS],check=True)
    subprocess.run(['xcrun','xctrace','export','--input',trace,'--xpath','/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]','--output',report],check=True)
    base=int((WORK/'load.txt').read_text(),16)
    symbols=subprocess.check_output([LLVM/'llvm-nm','-n',folder/'profile.dylib'],text=True)
    code=sorted((int(parts[0],16),parts[2]) for line in symbols.splitlines() if len(parts:=line.split())==3 and parts[1] in ('t','T'));addresses=[addr for addr,_ in code];frames={};traces={};tops=collections.Counter()
    number=json.loads((DATA/'map.json').read_text())[CASES[case][0]][0];scope=f'_region{number}'
    for row in xml.parse(report).iter('row'):
        stack=row.find('tagged-backtrace');names=[]
        if stack is None:continue
        if 'ref' in stack.attrib:names=traces[stack.get('ref')]
        else:
            for frame in stack.findall('frame'):
                if 'ref' in frame.attrib:names.append(frames[frame.get('ref')]);continue
                name=frame.get('name');offset=int(frame.get('addr'),16)-base
                if addresses[0]<=offset<=addresses[-1]+128:name=code[bisect.bisect_right(addresses,offset)-1][1]
                frames[frame.get('id')]=name;names.append(name)
            traces[stack.get('id')]=names
        if scope in names:tops[names[0]]+=1
    assert sum(tops.values())>0,'剖析栈没有被测函数'
    print(json.dumps(dict(samples=sum(tops.values()),top=tops.most_common(15)),ensure_ascii=False))


if __name__=='__main__':profile()
