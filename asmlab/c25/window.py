"""固定二进制，随机交错两个工作窗口；记录子进程全寿命 CPU 时间。"""
import itertools,json,os,random,subprocess,sys
from pathlib import Path
from paired import cases,sample

if os.name=='nt':
    case,core,count=sys.argv[1:]
    print(json.dumps(sample(case,core,'p',int(count),True)))
else:
    script=subprocess.check_output(['wslpath','-w',str(Path(__file__).resolve())],text=True).strip()
    python='/mnt/c/Users/rgliang/AppData/Local/Programs/Python/Python312/python.exe'
    rng=random.Random(2505)
    for trial in range(5):
        jobs=list(itertools.product(cases,('proved','lua'),('wsl','p'),(20400,204000)))
        rng.shuffle(jobs)
        for case,core,system,count in jobs:
            row=sample(case,core,system,count,True) if system=='wsl' else json.loads(subprocess.check_output([python,script,case,core,str(count)]))
            print(json.dumps(dict(trial=trial,**row)),flush=True)
