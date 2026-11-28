"""在真实补丁的第二、第五和最后一行制造故障，与未插桩的执行器比对。"""
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys

art,oracle,prototype,metal=map(Path,sys.argv[1:]);worker=Path(__file__).with_name('frame_worker.py').resolve()
for variant,kind,bad in [('arithmetic','Overflow',2147483645),('divide','DivideZero',999999)]:
    original,body=(art/variant/'game.exec').read_text().split('\n',1)
    for lane in [1,4,7]:
        config=json.loads(original);config['installed']=config['installed'][:8];config['installed'][lane][2]['durability']=bad
        for limited in (False,True):
            if limited:config['budget']=1
            path=art/variant/'numeric.exec';path.write_text(json.dumps(config)+'\n'+body);reference=subprocess.check_output([oracle,path]);expected=json.loads(reference)['status'];assert expected['kind']==('Abandoned' if limited else kind),expected
            if not limited:assert 'trial::alter' in expected['semanticSite']['node'] and 'layer' in expected['semanticSite']['node']
            for mode in ('cpu','wgsl','metal'):
                command=shlex.join([sys.executable,'-B',str(worker),mode,variant,str(metal) if mode=='metal' else 'clang','--live']);result=subprocess.run([prototype,path],env={**os.environ,'BATCHLAB_WORKER':command},capture_output=True,check=True);assert result.stdout==reference and '8' in result.stderr.decode(),(mode,lane,expected);print(json.dumps(dict(patch=variant,lane=lane,limited=limited,mode=mode,status=expected,sha256=hashlib.sha256(reference).hexdigest())),flush=True)
