"""从真实查询每次给累加器的写入取差，不用优化实现计算期望值。"""
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from effects import decode

source,tools,dest=map(Path,sys.argv[1:]);original,body=source.read_text().split('\n',1);program=decode(source)
def run(config,entry,extra=''):
    config['entry']=entry
    with tempfile.NamedTemporaryFile('w',dir='/tmp') as stream:
        stream.write(json.dumps(config)+'\n'+body+extra);stream.flush();trace=subprocess.check_output([tools/'faux-exec',stream.name],text=True)
    assert trace.endswith('commit 1\n'),'裁判没有提交';return trace

def extract(trace,name,start_op='AdvanceEntity'):
    contributions=[];total=0;pending=None
    for line in trace.splitlines():
        if f'"{name}"' not in line:continue
        if f' {start_op}' in line:
            if pending is not None:contributions.append(pending)
            pending=0
        match=re.search(r' Write (-?\d+)$',line)
        if match and pending is not None:
            current=int(match[1]);pending=current-total;total=current
    return contributions

count=257;config=json.loads(original);name='buggy::count_up';component='tidegarden.model::';position=dict(x=0,y=0)
states=[index%3 for index in range(count)]
for index,state in enumerate(states):
    config['installed'].extend([[index+1,component+'Ray',dict(at=position,fed=0,mood={['Flee','Idle','Home'][state]:{}},nest=position)],
                               [index+1,component+'Mote',dict(kind='salt',at=position)]])
trace=run(config,name);first,second=trace.split(' OpenQuery',1)
for tag,expected,expression in [('calm',extract(first,name),'Gt'),('motes',extract(second,name,'AdvanceQuery'),None)]:
    assert len(expected)==count,(tag,len(expected));ir=([['calc','temp',expression,'row.durability','0','计数条件']],'temp') if expression else ([], '1')
    (dest/(tag+'.case')).write_text(json.dumps(dict(ir=ir,values=states,limits=[0]*count,expected=expected)))

config=json.loads(original);name='tidegarden.weather::shelter_at';kinds=config['layouts']['Id<tidegarden.data::Reefs>']['RegistryId'];defs=next(args[2] for _,op,args in program[name][1] if op=='RegistryLookup');distances=[];radii=[];powers=[]
for index in range(count):
    kind=kinds[index%len(kinds)];cell=dict(x=16+index%9-4,y=16+index%7-3);config['installed'].append([index+1,component+'Reef',dict(cell=cell,kind=kind,durability=20,bond=0)])
    distances.append(abs(cell['x']-16)+abs(cell['y']-16));radii.append(defs[kind]['radius'] if defs[kind]['role']['$tag']==3 else -1);powers.append(defs[kind]['power'])
extra='''region probe {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"tidegarden.model::Cell"},"c":{"Value":"tidegarden.model::Cell"},"n":{"Value":"i32"}},"owner":null,"lower":null}
cell:0 - Resource ["p","$literal:[\\"tidegarden.model::Cell\\",{\\"x\\":16,\\"y\\":16}]"]
cell:1 ! Read ["c","p"]
sum:0 ! Call ["n","tidegarden.weather::shelter_at",{"cell":"c"}]
sum:3 - Return "n"
'''
expected=extract(run(config,'probe',extra),name);assert len(expected)==count
ir=([['calc','miss','Gt','row.durability','registry.durability','半径'],['if','contribution','miss',[[],'0'],[[],'power']]],'contribution')
(dest/'shelter.case').write_text(json.dumps(dict(ir=ir,values=distances,limits=radii,powers=powers,expected=expected)))
