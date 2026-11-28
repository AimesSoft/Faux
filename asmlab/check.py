"""把旧负载文本的私有快捷操作展开为 exec 能直接检查的等价操作。"""
import json,os,subprocess,shutil
from lower import lab,cases,read
from core import variants,followup

def canonical(case):
    _,cfg,regions=read(case);cfg['layouts']['fix']={'Number':'Fix'};lines=[json.dumps(cfg)]
    for name,(header,rows) in regions.items():
        slots=header['slots'];slots['$imm']={'Value':'i32'}
        if case=='math' and name=='tick':
            for key in ('a','b','$four'):slots[key]={'Value':'fix'}
        if case=='array' and name=='tick':slots['$pool']={'Inout':'Ints'}
        lines.append('region '+name+' '+json.dumps(header))
        def emit(site,op,args,can_fail):lines.append(f'{site} {"!" if can_fail else "-"} {op} '+json.dumps(args))
        entries={site:({'MulImm':'$imm.','RemImm':'$imm.','Quarter':'$four.','Literal':'$pool.'}.get(op,'')+site) for site,op,_ in rows}
        for site,op,args in rows:
            if op=='Branch':args=[args[0],entries[args[1]],entries[args[2]]]
            if op=='Back':args=entries[args]
            if op in ('RemImm','MulImm'):
                emit('$imm.'+site,'Int',['$imm',args[2]],False);emit(site,'Arithmetic32',[args[0],op[:-3],args[1],'$imm'],True)
            elif op in ('ToFix','FromFix'):emit(site,'Convert',args,True)
            elif op=='FixAdd':emit(site,'Numeric',[args[0],'Add',*args[1:]],True)
            elif op=='Quarter':
                emit('$four.'+site,'Int',['$imm',4],False);emit('$fix.'+site,'Convert',['$four','$imm'],True);emit(site,'Numeric',[args[0],'Div',args[1],'$four'],True)
            elif op=='Record':emit(site,'PackRecord',[args[0],args[2]],False)
            elif op=='Literal':
                emit('$pool.'+site,'Resource',['$pool',args[1]],False);emit(site,'Read',[args[0],'$pool'],True)
            else:emit(site,op,args,op not in ('Int','Resource','Return','Branch','Less','Copy','Local'))
    return '\n'.join(lines)+'\n'
if __name__=='__main__':
  work=lab/'build'; crate=work/'oracle';(crate/'src').mkdir(exist_ok=True,parents=True);shutil.copyfile(lab/'oracle.rs',crate/'src/main.rs');shutil.copyfile(work/'vm/build.rs',crate/'build.rs');(crate/'Cargo.toml').write_text('[package]\nname="lab-check"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nfaux-vm={path="../vm"}\nfaux-exec={path="../exec"}\nserde_json="1"\n');env=dict(os.environ,CARGO_TARGET_DIR='/tmp/asmlab-target');subprocess.run(['cargo','build','--offline','--release'],cwd=crate,env=env,check=True)
  with (lab/'raw/differential-rerun.jsonl').open('w') as log:
    for case in cases:
        canon=work/'inputs'/f'{case}.canon';canon.write_text(canonical(case))
        for mode in ['selected',*followup,'batch']:
            proc=subprocess.run(['/tmp/asmlab-target/release/lab-check',work/'inputs'/f'{case}.exec',canon],env=dict(env,ASM_MODE=mode),capture_output=True,text=True)
            if proc.returncode:raise RuntimeError(f'{case} {mode}\n{proc.stderr[-1800:]}')
            log.write(json.dumps(dict(case=case,mode=mode,checks=[json.loads(line) for line in proc.stdout.splitlines()]))+'\n');log.flush()
