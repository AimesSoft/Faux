import json
import os
import subprocess
from c19 import CASES,DATA,ROOTS,WORK,MAC

def check(case,modes=('ideal','whole','cap10','cap25','cap50','cap100','regs','fact')):
    name,_,kind=CASES[case];result=[]
    for budget in [7,61]:
        env=dict(os.environ,REGIONLAB_COUNT='20',REGIONLAB_KIND=str(kind),REGIONLAB_ROOT={'shelter_at':'lab::shelter','nearest_mote':'lab::nearest'}.get(case,name),REGIONLAB_BUDGET=str(budget),REGIONLAB_REPS='0',REGIONLAB_ORDER=','.join(modes),REGIONLAB_VARIANTS=str(WORK/case))
        if not MAC:env['LD_PRELOAD']=':'.join(str(WORK/case/(mode+'.dylib')) for mode in modes)
        binary=os.environ.get('C19_BIN','/tmp/regionlab-target/release/clocklab' if MAC else '/tmp/regionlab-c19-target/release/regionlab')
        proc=subprocess.run([binary,'fixture-core',DATA,*ROOTS],env=env,capture_output=True,text=True)
        if proc.returncode:raise RuntimeError(proc.stderr)
        rows=list(map(json.loads,proc.stdout.splitlines()));assert len(rows)==len(modes) and all((r['state'],r['fault'])==(rows[0]['state'],rows[0]['fault']) for r in rows)
        result.append([budget,rows[0]['fault']])
    assert any(fault is not None for _,fault in result);return result

if __name__=='__main__':print(json.dumps({case:check(case) for case in CASES},indent=2,ensure_ascii=False))
