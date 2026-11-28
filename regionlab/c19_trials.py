import hashlib
import json
import os
import random
import re
import statistics
import subprocess
import sys
from pathlib import Path

from c19 import CASES,ROOTS,DATA,WORK,MAC


def trial(case,count,repeat,modes):
    name,key,kind=CASES[case]; modes=list(modes)
    random.Random(1917+repeat).shuffle(modes)
    env=dict(os.environ, REGIONLAB_VARIANTS=str(WORK/case),REGIONLAB_ORDER=','.join(modes),REGIONLAB_CLOCK='1',REGIONLAB_COUNT=str(count),REGIONLAB_KIND=str(kind),REGIONLAB_REPS=str(4 if count==10 else 1 if count==1000 else 0),REGIONLAB_ROOT={'nearest_mote':'lab::nearest','shelter_at':'lab::shelter'}.get(case,name))
    binary=os.environ.get('C19_BIN','/tmp/regionlab-target/release/clocklab' if MAC else '/tmp/regionlab-c19-target/release/regionlab')
    if not MAC:env['LD_PRELOAD']=':'.join(str(WORK/case/(mode+'.dylib')) for mode in modes)
    result=subprocess.run([binary,'fixture-core',DATA,*ROOTS],env=env,capture_output=True,text=True)
    if result.returncode:raise RuntimeError(result.stderr)
    rows=list(map(json.loads,result.stdout.splitlines()));hits=re.findall(r'命中 (\d+) (\d+)',result.stderr)
    assert len(hits)==len(modes) and len(set(hits))==1 and int(hits[0][0])>0,(case,hits)
    assert len(rows)==len(modes) and all(row['fault']==rows[0]['fault'] and row['state']==rows[0]['state'] for row in rows),case
    return dict(case=case,count=count,repeat=repeat,hits=int(hits[0][0])//int(hits[0][1]),fault=rows[0]['fault'],state=hashlib.sha256(json.dumps(rows[0]['state'],sort_keys=True).encode()).hexdigest(),samples={r['mode']:r['ns'] for r in rows})


if __name__=='__main__':
    for count in map(int,sys.argv[1].split(',')):
        for case in CASES:
            for repeat in range(int(sys.argv[2])):
                row=trial(case,count,repeat,sys.argv[3:]);print(json.dumps(row,separators=(',',':')),flush=True)
