"""核对四个后端独立计算的入口列，再与未装探针的完整游戏逐帧比较。"""
import collections
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

root=Path(__file__).resolve().parent
cases,script,variant,ref,game=map(Path,sys.argv[1:]);variant=str(variant);folder=cases/variant
run=lambda cmd,**kw:subprocess.run(cmd,check=True,**kw)
hosts=sorted(f.stem for f in folder.glob('*.json') if f.stem.startswith(('std.','tidegarden.')))
mods=sorted(f.stem for f in folder.glob('*.json') if f.stem not in hosts)
args=[str(folder),str(script),*hosts,'--mods',*mods];reference=run([ref,*args],stdout=subprocess.PIPE,stderr=subprocess.DEVNULL).stdout
with_probe=run([game,*args],capture_output=True);assert with_probe.stdout==reference,'采集入口改变了基线'
requests=with_probe.stderr;entries=list(map(json.loads,requests.splitlines()));hits=collections.Counter(tag for _,tag,_ in entries);totals=collections.Counter()
for _,tag,rows in entries:totals[tag]+=len(rows)
commands={'M5 CPU':[sys.executable,'-B',root/'frame_worker.py','cpu',variant,'clang'],
 'M5 GPU':[sys.executable,'-B',root/'frame_worker.py','wgsl',variant],
 'i7 CPU':['ssh','workstation-wsl',f'wsl -e python3 -B /home/rgliang/faux/batchlab/frame_worker.py cpu {variant} /usr/lib/llvm-21/bin/clang'],
 'RTX GPU':['ssh','workstation-wsl',f'cd /d %USERPROFILE%\\faux\\batchlab && set "PYTHONPATH=deps" && python -B frame_worker.py wgsl {variant}']}
answers=None;hashit=lambda content:hashlib.sha256(content).hexdigest();receipts={}
for name,cmd in commands.items():
    result=run(cmd,input=requests,stdout=subprocess.PIPE).stdout.replace(b'\r\n',b'\n');assert answers is None or result==answers,'后端行值不同';answers=result;receipts[name]=hashit(result)
path=Path('/tmp')/('batchlab-frame-columns-'+cases.name+'-'+variant+'.jsonl');path.write_bytes(answers)
result=run([game,*args],env={**os.environ,'BATCHLAB_COLUMNS':str(path)},stdout=subprocess.PIPE).stdout;assert result==reference,'整帧快照不同'
frames=[json.loads(line) for line in result.splitlines()];print(json.dumps(dict(variant=variant,frames=len(frames),faults=sum(frame['fault'] is not None for frame in frames),queries=hits,rows=totals,columns=receipts,frames_sha256=hashit(result))))
