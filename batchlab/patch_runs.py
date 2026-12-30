"""逐个织入补丁，以真实查询为入口，在 Mac 的两种指令集上核对完整执行轨迹。"""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
from effects import decode, inspect, queries

base,tools,other,work=map(Path,sys.argv[1:5]);work=work.resolve();assert work.is_relative_to(Path('/tmp').resolve());work.mkdir(exist_ok=True)
forms={'arithmetic':'value + 2','conditional':'if value > 0 { value } else { 1 }','call':'adjust(value)','resource':'world.storm.level += 1\n value','destroy':'erase()\n value'}
hosts=[];mods=[];sites=[]
for directory in ('std','demo/src/game','demo/src/mods'):
    for src in sorted((base/directory).glob('*.fox')):
        text=src.read_text();module=re.search(r'^module (\S+)',text,re.M)[1];lines=[]
        for line in text.splitlines():
            decl=re.match(r'(?:fn|system|task|action) (\w+)',line)
            if decl:fn=decl[1]
            if re.match(r'\s*for .*\bquery\(',line):
                key='probe'+str(len(sites));sites.append((module,fn,key));before,after=line.split('{',1);line=before+'{\n        let trial = #'+key+' 0\n'+after
            lines.append(line)
        target=work/(module+'.fox');target.write_text('\n'.join(lines)+'\n');(mods if directory.endswith('mods') else hosts).append(target)

def seed(config,name):
    prefix='tidegarden.model::';cell=dict(x=3,y=3);pos=dict(x=3<<32,y=3<<32)
    for index in range(1,9):
        for component,value in [('Reef',dict(cell=cell,kind=('filter','shelter','refinery','deflector')[(index-1)%4],durability=12,bond=0)),('Store',dict(stock={},wanted={'some':'salt'})),('Mote',dict(kind='salt',at=pos)),('Ray',dict(at=pos,fed=0,mood={'Idle':{}},nest=cell)),('Deflector',dict(flow={'dx':0,'dy':0}))]:config['installed'].append([index,prefix+component,value])
    if name.endswith('::batter'):config['resources'][prefix+'storm'][1].update(level=1,remaining=60)

def entry(config,name,signature):
    config['entry']=name
    if not signature['params']:return ''
    slots={};args={};ops=[]
    for param,kind in signature['params']:
        layout=kind['Value'];value=4 if layout=='i32' else dict(x=8,y=8);slot='place_'+param;src='arg_'+param;slots.update({slot:{'Inout':layout},src:kind});args[param]=src
        config['resources'][slot]=[layout,value];ops.extend([('-', 'Resource',[slot,slot]),('!','Read',[src,slot])])
    result=signature['result'];slots['result']={'Value':result};ops.extend([('!','Call',['result',name,args]),('-','Return','result')]);config['entry']='driver'
    return 'region driver '+json.dumps(dict(signature=dict(params=[],result=result),slots=slots,owner=None,lower=None))+'\n'+''.join(f'driver{index}:0 {flag} {op} {json.dumps(args)}\n' for index,(flag,op,args) in enumerate(ops))

def trace(executable,program):return subprocess.check_output([executable,program]).decode()

for module,fn,key in sites:
    for variant,expression in forms.items():
        name=module+'::'+fn;patch='change_'+key;folder=work/(key+'-'+variant);folder.mkdir(exist_ok=True);art=folder/'art';trial=folder/'trial.fox';script=folder/'zero.json';script.write_text('{"frames":0}')
        trial.write_text(f'module trial : sim\nuse tidegarden.model.*\nuse {module}.{fn}\nfn adjust(value:i32)->i32 {{ value + 1 }}\nfn erase() {{ for (id, _) in query(Reef) {{ destroy(id); return }} }}\npatch {patch} on {fn} at expr #{key} {{ map(value) {{ {expression} }} }}\n');sources=mods+[trial];dump=folder/'game.exec'
        if not dump.exists():
            subprocess.run([tools/'fauxc','emit',*hosts,*[val for source in sources for val in ('--mod',source)],'-o',art],stdout=subprocess.DEVNULL,check=True)
            with dump.open('wb') as stream:subprocess.run([tools/'batchdump',art,script,*[src.stem for src in hosts],'--mods',*[src.stem for src in sources]],stdout=stream,check=True)
        regions=decode(dump);header,steps=regions[name];mark='"trial::'+patch+'"';at=next(index for index,(site,op,args) in enumerate(steps) if mark in site);start,end,site=min((loop for loop in queries(steps) if loop[0]<=at<=loop[1]),key=lambda loop:loop[1]-loop[0]);blockers,extra=inspect(regions,name,start,end)
        head,body=dump.read_text().split('\n',1);config=json.loads(head);seed(config,name);body+=entry(config,name,header['signature']);fixture=folder/'run.exec'
        def run():
            fixture.write_text(json.dumps(config)+'\n'+body);arm=trace(tools/'faux-exec',fixture);assert arm==trace(other,fixture),'两种指令集的轨迹不同';return arm
        normal=run();lines=normal.splitlines();hits=[index for index,line in enumerate(lines) if steps[at][0]+' ' in line];assert hits,(key,name,variant,'实际执行未命中目标补丁');pivot=hits[min(1,len(hits)-1)];charges=[index for index,line in enumerate(lines) if re.search(r' Charge \S+ \d+/\d+$',line)];following=next((index for index in charges if index>=pivot),None)
        if following is None:following=next((index for index in charges if index>=hits[0]),None)
        receipt=dict(probe=key,region=name,patch=variant,loop=site,gpu=not(blockers|extra),hits=len(hits),normal=lines[-1],trace_sha256=hashlib.sha256(normal.encode()).hexdigest())
        if following is not None:
            remaining=int(re.search(r'(\d+)/\d+$',lines[following])[1]);config['budget']-=remaining+1;failure=run();expected=lines[following].split(' Charge ')[0];assert expected+' ' in failure and ' ! Abandoned owner=' in failure and 'rollback' in failure,'故障或回滚不符';actual=next(line for line in failure.splitlines() if ' ! Abandoned owner=' in line);assert actual.startswith(expected+' '),'首错与收费点不同';receipt.update(budget=config['budget'],fault=expected,failed_trace_sha256=hashlib.sha256(failure.encode()).hexdigest())
        print(json.dumps(receipt,ensure_ascii=False),flush=True)
