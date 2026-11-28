"""WSL 原生计时及原生、模拟器共用的裁判入口。"""
import json, os, random, subprocess, sys
from pathlib import Path

target, action = sys.argv[1:3]
bin_dir = Path(os.environ['CARGO_TARGET_DIR']) / target / 'release'
checks = json.loads(Path('results.json').read_text())['checks']
cases = 'math calls fields array patch0 patch1 patch3'.split()
prefix = sys.argv[3:]; env = dict(os.environ, ASM_MODE='proved')
rows = []; rng = random.Random(41093)
if action == 'check':
    for case in cases:
        text = subprocess.check_output([*prefix, bin_dir/'lab-check', f'inputs/{case}.exec', f'inputs/{case}.canon'],env=env,text=True,stderr=subprocess.DEVNULL)
        results = list(map(json.loads,text.splitlines())); assert len(results)==36
        rows.append(dict(case=case,results=results))
else:
    for trial in range(9):
        jobs = [(case,mode) for case in cases for mode in ('proved','vm','lua')]; rng.shuffle(jobs)
        for case, mode in jobs:
            count = 20400
            if mode == 'lua':
                text = subprocess.check_output(['luajit','-joff','ref-linux.lua',case,str(count)],text=True)
                ns,total = map(int,text.split())
            else:
                data = json.loads(subprocess.check_output([bin_dir/'faux-vm',f'inputs/{case}.exec',str(count)],env=dict(env,ASM_MODE=mode)))
                ns,total = data['ns'],data['total']
            assert total == checks[case][-1]*(count//17)%1000003
            rows.append(dict(case=case,mode=mode,trial=trial,ns=ns,count=count,total=total))
Path(target+'-'+action+'.json').write_text(json.dumps(rows))
