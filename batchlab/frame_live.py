"""不读取结果带；四端各自推进游戏并核对每一帧的原始字节。"""
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys

root=Path(__file__).resolve().parent
cases,script,reference,game=map(Path,sys.argv[1:5]);mode=sys.argv[5]
for name in ('plain','arithmetic','conditional','call'):
    folder=cases/name;hosts=sorted(p.stem for p in folder.glob('*.json') if p.stem.startswith(('std.','tidegarden.')));mods=sorted(p.stem for p in folder.glob('*.json') if p.stem not in hosts)
    args=[str(folder),str(script),*hosts,'--mods',*mods]
    oracle=subprocess.run([reference,*args],stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,check=True).stdout
    worker=shlex.join([sys.executable,'-B',str(root/'frame_worker.py'),'cpu' if mode=='M5-CPU' else 'wgsl',name,'clang','--live'])
    if mode=='RTX':worker=shlex.join(['ssh','workstation-wsl',f'cd /d %USERPROFILE%\\faux\\batchlab && set "PYTHONPATH=deps" && python -B frame_worker.py wgsl {name} --live'])
    if mode=='MSL':worker=shlex.join([sys.executable,'-B',str(root/'frame_worker.py'),'metal',name,sys.argv[6],'--live'])
    if mode=='i7':
        linux='/home/rgliang/faux/batchlab';worker=f'python3 -B {linux}/frame_worker.py cpu {name} /usr/lib/llvm-21/bin/clang --live'
        linux_args=[f'{linux}/scar/{name}',f'{linux}/scar/frames.json',*args[2:]]
        shell='export '+shlex.quote('BATCHLAB_WORKER='+worker)+'; exec nice -n 19 /tmp/batchlab-target/release/faux-pipeline '+shlex.join(linux_args)
        command=['ssh','workstation-wsl','wsl -e bash -s']
    else:command=[game,*args]
    result=subprocess.run(command,input=shell.encode() if mode=='i7' else None,env={**os.environ,'BATCHLAB_WORKER':worker},check=True,stdout=subprocess.PIPE).stdout.replace(b'\r\n',b'\n');assert result==oracle,'实时后端整帧输出不同'
    print(json.dumps(dict(device=mode,variant=name,frames=len(result.splitlines()),sha256=hashlib.sha256(result).hexdigest())),flush=True)
