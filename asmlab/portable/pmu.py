"""只执行预先构建的二进制；结果从标准输出写入调用者的文件。"""
import json,os,random,subprocess,sys
from pathlib import Path

if os.geteuid()!=0:sys.exit('读取原始 PMU 事件需要 root；未启用替代计数器')
lab=Path(__file__).resolve().parents[1];binary='/tmp/asmlab-portable-target/aarch64-apple-darwin/release/faux-vm'
checks=json.loads((lab.parent/'bench/results.json').read_text())['checks'];count=204000;rows=[];rng=random.Random(7703)
for trial in range(5):
    jobs=[(case,mode,group) for case in ('math','calls','fields','array','patch0','patch1','patch3') for mode in ('proved','tuned','vm') for group in (0,1)];rng.shuffle(jobs)
    for case,mode,group in jobs:
        proc=subprocess.run([binary,lab/'build/inputs'/f'{case}.exec',str(count)],env={'ASM_MODE':mode,'ASMLAB_PMU_GROUP':str(group)},capture_output=True,text=True)
        if proc.returncode:sys.exit(proc.stderr)
        result=json.loads(proc.stdout);assert result['total']==checks[case][-1]*(count//17)%1000003,'校验值不同'
        events,=[json.loads(line[4:]) for line in proc.stderr.splitlines() if line.startswith('PMU ')];assert events['CORE_ACTIVE_CYCLE'] and events['INST_ALL'],'窗口内未计数'
        rows.append(dict(case=case,mode=mode,group=group,trial=trial,count=count,ns=result['ns'],events=events))
print(json.dumps(dict(seed=7703,max_active_samples=1,rows=rows),indent=1))
