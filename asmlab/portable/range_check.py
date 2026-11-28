"""用不同模数和非规范初值直接对照两条编译路径。"""
import ctypes, json, subprocess
from collections import Counter
from emit import encode, loop
from lower import lab
from portable.ranges import prove

work = lab/'build/portable'; raw = lab/'raw'
_, images = encode('tuned'); coverage = {}; rows=[]
for case,(unit,*_) in images.items():
    sites=[]
    for position,(kind,sequence) in enumerate(unit['ops']):
        if kind.startswith('Super'):
            guards,hits = prove(sequence)
            sites.extend(dict(kind=operation,site=unit['details'][position][phase],guards=guards) for phase,operation in hits.items())
    coverage[case] = dict(counts=dict(Counter(row['kind'] for row in sites)),sites=sites)

unit = images['fields'][0]; sequence = next(args for kind,args in unit['ops'] if kind.startswith('Super'))
template = (lab/'portable/core.c.in').read_text().split('BODIES')[0]
macros = template[:template.index('#if defined(__aarch64__)')] + template[template.index('#define CHARGE'):template.index('#ifdef TRAMPOLINE\n#define JUMP')] + template[template.index('static inline i32 reduce'):]
source = [macros,'#define STOP(kind) do{*remaining=budget;return kind;}while(0)']; cases=[]
for divisor in (2,17,1009,65537):
    changed = [(kind,(*args[:2],('const',divisor)) if kind=='RemImm' else args) for kind,args in sequence]
    invalid = list(changed); invalid[-2]=('Write',(changed[-2][1][0],88))
    assert not prove(invalid)[1], '无法保持字段不变量却接受了证明'
    for suffix,fast in [('base',False),('fast',True)]:
        source.append(f'unsigned run{divisor}{suffix}(u64 *frame,u64 *block,u64 *remaining) {{ Context data={{0}};Context *ctx=&data;ctx->length=2;u64 budget=*remaining;'+loop('匿名循环',changed,fast)+'STOP(0);}')
    for left,right,limit,budget in [(1,1,divisor,divisor),(-divisor+1,divisor-1,3,8),(divisor,1,3,8),(2147483647,1,3,0),(1,1,divisor+1,0),(1,1,2,0)]:
        cases.append((divisor,left,right,limit,budget))
path=work/'verify-ranges.c';path.write_text('\n'.join(source));library=work/'verify-ranges.dylib'
subprocess.run(['cc','-O3','-dynamiclib',path,'-o',library],check=True); native=ctypes.CDLL(str(library)); word=ctypes.c_uint64
for divisor,left,right,limit,budget in cases:
    results=[]
    for suffix in ('base','fast'):
        cells=(word*32)(); cells[unit['slots']['one']]=1;cells[unit['slots']['limiti']]=limit
        block=(word*2)(left,right); remaining=word(budget)
        kind=getattr(native,f'run{divisor}{suffix}')(cells,block,ctypes.byref(remaining));results.append((kind,remaining.value,list(cells),list(block)))
    assert results[0]==results[1];rows.append(dict(divisor=divisor,left=left,right=right,limit=limit,budget=budget,exit=kind))

regions={}
for line in (lab/'build/demo/all.exec').read_text().splitlines()[1:]:
    if line.startswith('region '):
        _,name,_=line.split(' ',2);regions[name]=[]
    else:
        site,_,text=line.split(' ',2);op,_,args=text.partition(' ');regions[name].append((site,op,json.loads(args) if args else None))
edges=[]
for name,steps in regions.items():
    lookup={site:position for position,(site,_,_) in enumerate(steps)}
    for site,kind,header in steps:
        if kind!='Back':continue
        position=lookup[header]
        while steps[position][1]=='Mark':position+=1
        first=steps[position][1]
        body={op for _,op,_ in steps[position:lookup[site]]}
        rejected=sorted(body & {'AdvanceEntity','AdvanceFrozen','AdvanceArray','AdvanceQuery','AdvanceInput','Jump','Call','Yield','Builtin'})
        assert rejected, '出现无阻碍的回边，须对其构造归纳变量'
        edges.append(dict(region=name,site=site,header=header,first=first,rejected=rejected))
(raw/'c18-ranges.json').write_text(json.dumps(dict(bench=coverage,tests=rows,game=dict(regions=len(regions),instructions=sum(map(len,regions.values())),headers=dict(Counter(row['first'] for row in edges)),edges=edges,hits={})),ensure_ascii=False,indent=1))
