"""按每个织入制品的效果凭证选路，比较真实提交和回滚后的状态。"""
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys

catalog,work,oracle,prototype,metal=map(Path,sys.argv[1:]);worker=Path(__file__).with_name('frame_worker.py').resolve()
for record in map(json.loads,catalog.open()):
    folder=work/(record['probe']+'-'+record['patch']);head,body=(folder/'run.exec').read_text().split('\n',1);config=json.loads(head);original=json.loads((folder/'game.exec').open().readline());fixture=folder/'route.exec'
    for test,budget in [('ordinary',original['budget']),('limited',record['budget'])]:
        config['budget']=budget;fixture.write_text(json.dumps(config)+'\n'+body);reference=subprocess.check_output([oracle,fixture]);expected=json.loads(reference);modes=('cpu','wgsl','metal') if record['gpu'] else ('scalar',)
        for mode in modes:
            env={**os.environ,'BATCHLAB_AUDIT':'1','BATCHLAB_SITE':record['loop'] if record['gpu'] else '-'}
            if record['gpu']:env['BATCHLAB_WORKER']=shlex.join([sys.executable,'-B',str(worker),mode,'plain',str(metal) if mode=='metal' else 'clang','--live'])
            result=subprocess.run([prototype,fixture],capture_output=True,check=True,env=env);assert result.stdout==reference,(folder.name,test,mode,json.loads(result.stdout)['status'],expected['status'],json.loads(result.stdout)['budget'],expected['budget']);audit=[line for line in result.stderr.decode().splitlines() if line.startswith(('提交','重放'))];assert bool(audit)==record['gpu'],(folder.name,test,mode,'未按预期选路');print(json.dumps(dict(probe=record['probe'],patch=record['patch'],test=test,mode=mode,path=audit,status=expected['status'],state_sha256=hashlib.sha256(reference).hexdigest()),ensure_ascii=False),flush=True)
