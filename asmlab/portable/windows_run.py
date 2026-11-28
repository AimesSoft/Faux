"""从已设置亲和性的 cmd 启动，子进程继承同一掩码。"""
import ctypes, json, os, random, struct, subprocess, sys
from pathlib import Path

api = ctypes.windll.kernel32
api.GetCurrentProcess.restype = ctypes.c_void_p
api.GetProcessAffinityMask.argtypes = [ctypes.c_void_p,ctypes.POINTER(ctypes.c_size_t),ctypes.POINTER(ctypes.c_size_t)]
size = ctypes.c_ulong()
api.GetSystemCpuSetInformation(None,0,ctypes.byref(size),None,0)
buffer = ctypes.create_string_buffer(size.value)
assert api.GetSystemCpuSetInformation(buffer,size,ctypes.byref(size),None,0)
entries = []; offset = 0
while offset < size.value:
    width, kind = struct.unpack_from('<II',buffer,offset)
    if kind == 0:
        group,index,core,cache,numa,efficiency = struct.unpack_from('<HBBBBB',buffer,offset+12)
        entries.append(dict(group=group,index=index,core=core,efficiency=efficiency))
    offset += width
fastest = max(row['efficiency'] for row in entries)
cores = [row for row in entries if row['efficiency']==fastest]
mask = sum(1 << row['index'] for row in cores)
actual = ctypes.c_size_t(); system = ctypes.c_size_t()
assert api.GetProcessAffinityMask(api.GetCurrentProcess(),ctypes.byref(actual),ctypes.byref(system))
Path('topology.json').write_text(json.dumps(dict(rows=entries,mask=mask,actual=actual.value)))
assert len({row['core'] for row in cores})==8 and all(row['group']==0 for row in cores) and mask==actual.value==0xffff
if sys.argv[1:]==['topology']: sys.exit(0)
checks = json.loads(Path('results.json').read_text())['checks']; rng=random.Random(41093); rows=[]
for trial in range(9):
    jobs=[(case,mode) for case in 'math calls fields array patch0 patch1 patch3'.split() for mode in ('proved','vm','lua')];rng.shuffle(jobs)
    for case,mode in jobs:
        count=20400
        if mode=='lua':
            text=subprocess.check_output(['lj/src/luajit.exe','-joff','ref-win.lua',case,str(count)],text=True)
            ns,total=map(int,text.split())
        else:
            result=json.loads(subprocess.check_output(['target/release/faux-vm.exe',f'inputs/{case}.exec',str(count)],env=dict(os.environ,ASM_MODE=mode)))
            ns,total=result['ns'],result['total']
        assert total==checks[case][-1]*(count//17)%1000003
        rows.append(dict(case=case,mode=mode,trial=trial,ns=ns,count=count,total=total))
Path('windows-time.json').write_text(json.dumps(rows))
