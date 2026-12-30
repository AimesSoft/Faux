"""在临时副本给每个查询体加一个可定位表达式，再让真实前端和织入器处理模组。"""
from pathlib import Path
import json
import re
import subprocess
import sys
import tempfile
from effects import decode, inspect, queries

base, tools = map(Path,sys.argv[1:])
with tempfile.TemporaryDirectory(dir='/tmp',prefix='batchlab-patches-') as work:
    work=Path(work); hosts=[]; mods=[]; imports=set(); targets=[]
    for folder in ['std','demo/src/game','demo/src/mods']:
        for source in sorted((base/folder).glob('*.fox')):
            text=source.read_text(); module=re.search(r'^module (\S+)',text,re.M)[1]; lines=[]
            for line in text.splitlines():
                match=re.match(r'(?:fn|system|task|action) (\w+)',line)
                if match: function=match[1]
                if re.match(r'\s*for .*\bquery\(',line):
                    key='probe'+str(len(targets)); targets.append((function,key));imports.add(f'{module}.{function}')
                    before,after=line.split('{',1);line=before+'{\n        let trial = #'+key+' 0\n'+after
                lines.append(line)
            target=work/(module+'.fox'); target.write_text('\n'.join(lines)+'\n'); (mods if folder.endswith('mods') else hosts).append(target)
    bodies={'baseline':None,'arithmetic':'value + 2','conditional':'if value > 0 { value } else { 1 }',
            'call':'adjust(value)','resource':'world.storm.level += 1\n value','destroy':'erase()\n value'}
    original={}
    for variant,body in bodies.items():
        sources=mods.copy()
        if body:
            text='module trial : sim\nuse tidegarden.model.*\n'+''.join(f'use {target}\n' for target in sorted(imports))
            text+='fn adjust(value: i32) -> i32 { value + 1 }\nfn erase() { for (id, _) in query(Reef) { destroy(id); return } }\n'
            for function,key in targets: text+=f'patch change_{key} on {function} at expr #{key} {{ map(value) {{ {body} }} }}\n'
            path=work/'trial.fox';path.write_text(text);sources.append(path)
        art=work/variant;subprocess.run([tools/'fauxc','emit',*hosts,*[arg for path in sources for arg in ('--mod',path)],'-o',art],check=True)
        script=work/'run.json';script.write_text('{"frames":0}'); dump=work/'game.exec'
        with dump.open('w') as stream: subprocess.run([tools/'batchdump',art,script,*[p.stem for p in hosts],'--mods',*[p.stem for p in sources]],stdout=stream,check=True)
        regions=decode(dump)
        for name,(_,steps) in regions.items():
            if name.startswith('trial::'):continue
            for index,(start,end,site) in enumerate(queries(steps)):
                reasons,extra=inspect(regions,name,start,end); denied=sorted(reasons|extra); key=(name,index)
                if body is None:original[key]=denied
                else:
                    print(json.dumps(dict(patch=variant,region=name,loop=index+1,before=not original[key],after=not denied,
                        added=sorted(set(denied)-set(original[key])),reasons=denied),ensure_ascii=False))
