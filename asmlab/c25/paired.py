"""在工作站的同一把锁下交错测原生 PE 和 ELF，只比较进程内窗口。"""
import ctypes,json,os,random,statistics,subprocess,sys,time
from pathlib import Path

root=Path(__file__).resolve().parent
lab=root.parent/'asmlab-c18'
cases='math calls fields array patch0 patch1 patch3'.split()
count=20400

def sample(case,core,system,count=count,account=False):
    windows=os.name=='nt'; home=lab/'win' if windows else lab
    if windows:
        api=ctypes.windll.kernel32; handle=ctypes.c_void_p(-1)
        mask={'all':0xfffffff,'p':0xffff,'p0':1,'e':1<<16}[system]
        assert api.SetProcessAffinityMask(handle,ctypes.c_size_t(mask)), '无法绑定指定核'
    if core=='lua':
        cmd=[str(home/'lj/src/luajit.exe') if windows else 'luajit','-joff','ref-win.lua' if windows else 'ref-linux.lua',case,str(count)]
    else:
        cmd=[str(home/'target/release/faux-vm.exe') if windows else '/tmp/c18-asm-target/x86_64-unknown-linux-gnu/release/faux-vm',f'inputs/{case}.exec',str(count)]
    if account and not windows:
        import resource
        before=resource.getrusage(resource.RUSAGE_CHILDREN)
    start=time.perf_counter_ns();proc=subprocess.Popen(cmd,cwd=home,env=dict(os.environ,ASM_MODE='proved'),stdout=subprocess.PIPE);out,_=proc.communicate();wall=time.perf_counter_ns()-start
    extra={}
    if account and windows:
        times=[ctypes.c_uint64() for _ in range(4)]
        assert api.GetProcessTimes(ctypes.c_void_p(int(proc._handle)),*(ctypes.byref(value) for value in times)), '无法读取子进程时间'
        extra['cpu_ns']=100*(times[2].value+times[3].value)
    if account and not windows:
        after=resource.getrusage(resource.RUSAGE_CHILDREN)
        extra['cpu_ns']=round(1e9*(after.ru_utime+after.ru_stime-before.ru_utime-before.ru_stime))
    assert proc.returncode==0,'负载失败'
    if core=='lua': ns,total=map(int,out.split())
    else: result=json.loads(out);ns,total=result['ns'],result['total']
    checks=json.loads((home/'results.json').read_text())['checks'];assert total==checks[case][-1]*(count//17)%1000003,'工作结果不同'
    return dict(case=case,core=core,system=system,ns=ns,count=count,total=total,outer_ns=wall,**extra)

if __name__=='__main__':
    if os.name=='nt': print(json.dumps(sample(*sys.argv[1:])))
    else:
        python='/mnt/c/Users/rgliang/AppData/Local/Programs/Python/Python312/python.exe'
        script=subprocess.check_output(['wslpath','-w',__file__],text=True).strip(); rng=random.Random(2501)
        with (root/'paired.jsonl').open('x') as output:
            for trial in range(5):
                jobs=[(case,core,system) for case in cases for core in ('proved','lua') for system in ('wsl','p','all')]
                jobs += [(case,core,system) for case in ('fields','math') for core in ('proved','lua') for system in ('p0','e')];rng.shuffle(jobs)
                for case,core,system in jobs:
                    row=sample(case,core,system) if system=='wsl' else json.loads(subprocess.check_output([python,script,case,core,system]));row['trial']=trial;print(json.dumps(row),file=output,flush=True)
