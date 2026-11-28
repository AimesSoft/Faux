"""同一 Windows 进程驱动器交错启动相同文件，仅改变被测目录。"""
import hashlib,itertools,json,os,random,shutil
from pathlib import Path
import paired

source=Path(os.environ['C25_WIN'])
native=Path(__file__).resolve().parent/'native'/'win'
files=['target/release/faux-vm.exe','lj/src/luajit.exe','ref-win.lua','results.json']
files += [str(path.relative_to(source)) for path in (source/'lj/src').glob('*.dll')]
files += [f'inputs/{case}.exec' for case in paired.cases]
for name in files:
    target=native/name
    target.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(source/name,target)
    assert hashlib.sha256(target.read_bytes()).digest()==hashlib.sha256((source/name).read_bytes()).digest(), '复制前后文件不符'
rng=random.Random(2511)
for trial in range(5):
    jobs=list(itertools.product(paired.cases,('proved','lua'),('ntfs','wslshare')))
    rng.shuffle(jobs)
    for case,core,location in jobs:
        paired.lab=(native if location=='ntfs' else source).parent
        row=paired.sample(case,core,'p',20400,True)
        print(json.dumps(dict(trial=trial,location=location,**row)),flush=True)
