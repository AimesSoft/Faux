import ctypes,json,os,random,subprocess,sys,time
from pathlib import Path

root=Path(__file__).resolve().parent;wins=os.name=='nt';cases='math calls fields array patch0 patch1 patch3'.split()
def sample(case):
    if wins: assert ctypes.windll.kernel32.SetProcessAffinityMask(ctypes.c_void_p(-1),65535)
    library=ctypes.CDLL(str(root/('hot.dll' if wins else 'hot.so')));entry=library.hot;entry.restype=ctypes.c_uint64;index=cases.index(case);entry(index,17);count=20400
    start=time.perf_counter_ns();value=entry(index,count);ns=time.perf_counter_ns()-start;assert value!=(1<<64)-1,'热段非正常返回'
    return dict(case=case,ns=ns,count=count,checksum=value,system='p' if wins else 'wsl')
if __name__=='__main__':
    if wins: print(json.dumps(sample(sys.argv[1])))
    else:
        python='/mnt/c/Users/rgliang/AppData/Local/Programs/Python/Python312/python.exe';script=subprocess.check_output(['wslpath','-w',__file__],text=True).strip();rng=random.Random(2503);checks={}
        with (root/'hot.jsonl').open('x') as output:
            for trial in range(5):
                jobs=[(case,system) for system in ('p','wsl') for case in cases];rng.shuffle(jobs)
                for case,system in jobs:
                    row=sample(case) if system=='wsl' else json.loads(subprocess.check_output([python,script,case]));assert row['checksum']==checks.setdefault(case,row['checksum']);print(json.dumps(dict(trial=trial,**row)),file=output,flush=True)
