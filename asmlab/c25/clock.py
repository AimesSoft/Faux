import ctypes,json,os,random,subprocess,sys,time
from pathlib import Path

root=Path(__file__).resolve().parent;windows=os.name=='nt'
def measure(system):
    metadata={}
    if windows:
        api=ctypes.windll.kernel32;handle=ctypes.c_void_p(-1);mask={'p':65535,'all':(1<<28)-1,'p0':1,'e':1<<16}[system];assert api.SetProcessAffinityMask(handle,ctypes.c_size_t(mask));metadata['priority']=api.GetPriorityClass(handle)
    library=ctypes.CDLL(str(root/('clock.dll' if windows else 'clock.so')));library.ticks.restype=library.chain.restype=ctypes.c_uint64
    start=time.perf_counter_ns();before=library.ticks();cpu=time.thread_time_ns();value=library.chain();cpu=time.thread_time_ns()-cpu;tsc=library.ticks()-before;ns=time.perf_counter_ns()-start
    assert value==pow(17,320000000,1<<64)
    return dict(system=system,ns=ns,thread_ns=cpu,tsc=tsc,**metadata)
if __name__=='__main__':
    if windows: print(json.dumps(measure(sys.argv[1])))
    else:
        python='/mnt/c/Users/rgliang/AppData/Local/Programs/Python/Python312/python.exe';script=subprocess.check_output(['wslpath','-w',__file__],text=True).strip();rng=random.Random(2502)
        with (root/'clock.jsonl').open('x') as output:
            for trial in range(7):
                jobs=['wsl','p','p0','all','e'];rng.shuffle(jobs)
                for system in jobs:
                    row=measure(system) if system=='wsl' else json.loads(subprocess.check_output([python,script,system])); print(json.dumps(dict(trial=trial,**row)),file=output,flush=True)
