import ctypes,json,os,random,subprocess,sys
from pathlib import Path
from gate import root,signature
directory=Path(sys.argv[1]).resolve()
assert signature(directory)==json.loads((root/'verified.json').read_text())['binary'],'计时制品未通过构建裁判'
if os.name=='nt':assert ctypes.windll.kernel32.SetProcessAffinityMask(ctypes.c_void_p(-1),1),'无法绑定大核'
rng=random.Random(2929);modes=json.loads((root/'modes.json').read_text());checks=json.loads((root/'results.json').read_text())['checks'];count=20400
for trial in range(11):
    jobs=[(case,mode) for case in checks if case in 'math calls fields array patch0 patch1 patch3'.split() for mode in modes];rng.shuffle(jobs)
    for case,mode in jobs:
        row=json.loads(subprocess.check_output([directory/('faux-vm.exe' if os.name=='nt' else 'faux-vm'),root/'inputs'/f'{case}.exec',str(count)],env=dict(os.environ,ASM_MODE=mode),stderr=subprocess.PIPE));assert row['total']==checks[case][-1]*1200%1000003,'计时结果不同';print(json.dumps(dict(trial=trial,case=case,mode=mode,count=count,**row)),flush=True)
