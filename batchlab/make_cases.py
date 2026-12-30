"""把真实的算式补丁织入 mend，从执行形截取本行计算，由 exec 给出裁判列。"""
import json
from pathlib import Path
import re
import subprocess
import sys
from effects import decode,queries

base,tools,out=map(Path,sys.argv[1:]);out.mkdir(exist_ok=True,parents=True)
sources=sorted((base/'std').glob('*.fox'))+sorted((base/'demo/src/game').glob('*.fox')); mods=sorted((base/'demo/src/mods').glob('*.fox'))
source=next(path for path in sources if path.name=='weather.fox');weather=out/'weather.fox';weather.write_text(source.read_text().replace('reef.durability + 1','#growth (reef.durability + 1)'));sources[sources.index(source)]=weather
script=out/'script.json';script.write_text('{"frames":0}')
for variant,expression in {'plain':None,'arithmetic':'value + 2','conditional':'if value > 0 { value + 2 } else { value - 1 }','call':'change(value)','divide':'value / (value - 1000000)'}.items():
    subset=mods.copy();art=out/variant
    if expression:
        patch=out/'trial.fox';patch.write_text('module trial : sim\nuse tidegarden.weather.mend\nfn change(value:i32)->i32 { value + 3 }\npatch alter on mend at expr #growth { map(value) { '+expression+' } }\n');subset.append(patch)
    subprocess.run([tools/'fauxc','emit',*sources,*[item for path in subset for item in ('--mod',path)],'-o',art],check=True)
    modules=[json.loads(path.read_text())['pkg'] for path in sorted(art.glob('*.json'))]; hosts=[name for name in modules if name.startswith(('std.','tidegarden.'))]
    program=subprocess.check_output([tools/'batchdump',art,script,*hosts,'--mods',*[path.stem for path in subset]],text=True)
    head,body=program.split('\n',1); config=json.loads(head);name='tidegarden.weather::mend';config['entry']=name
    ids=config['layouts']['Id<tidegarden.data::Reefs>']['RegistryId']; values=[(row*47)%331-100 for row in range(257)]
    config['installed']=[[row+1,'tidegarden.model::Reef',dict(kind=ids[row%len(ids)],durability=value,cell=dict(x=0,y=0),bond=0)] for row,value in enumerate(values)]
    exe=art/'game.exec';exe.write_text(json.dumps(config)+'\n'+body);regions=decode(exe);steps=regions[name][1];start,end,_=next(queries(steps));
    cap=next(args[2] for _,op,args in steps[start:end] if op=='RegistryLookup'); limits=[cap[ids[row%len(ids)]]['durability'] for row in range(len(values))]
    trace=subprocess.check_output([tools/'faux-exec',exe],text=True);expected=[int(value) for value in re.findall(r'^.* Write (-?\d+)$',trace,re.M)];assert len(expected)==len(values)
    first=next(index for index in range(start,end) if steps[index][1]=='EntityComponent');serial=0
    def compile_path(region,pc,env,stop):
        global serial
        code=[];ops=regions[region][1];addresses={site:index for index,(site,_,_) in enumerate(ops)}
        while True:
            site,op,args=ops[pc];pc+=1
            if op in ('Read','Local','ReadOnlyLocal','Copy'):env[args[0]]=env[args[1]]
            elif op=='EntityComponent':env[args[0]]='row'
            elif op=='RegistryLookup':assert env[args[1]]=='row.kind';env[args[0]]='registry'
            elif op=='Field':env[args[0]]=env[args[1]]+'.'+args[2]
            elif op=='Int':env[args[0]]=str(args[1])
            elif op=='Numeric' or op=='Builtin':
                dest,operator=args[:2]; operands=args[2] if op=='Builtin' else args[2:];serial+=1;target='temp'+str(serial)
                code.append(['calc',target,operator,*[env[key] for key in operands],site]);env[dest]=target
            elif op=='Call':
                dest,target,window=args;child={key:env[value] for key,value in window.items()};sub,result=compile_path(target,0,child,'Return');code+=sub;env[dest]=result
            elif op=='Branch':
                branches=[compile_path(region,addresses[target],env.copy(),stop) for target in args[1:]]
                serial+=1;target='temp'+str(serial);code.append(['if',target,env[args[0]],*branches]);return code,target
            elif op=='Jump':pc=addresses[args]
            elif op=='Mark':pass
            elif op==stop:
                if op=='Write':assert env[args[0]]=='row.durability'
                return code,env[args[1] if op=='Write' else args]
            else:raise ValueError('未实现该指令：'+op)
    ir=compile_path(name,first,{},'Write');(out/(variant+'.case')).write_text(json.dumps(dict(ir=ir,values=values,limits=limits,expected=expected)))
