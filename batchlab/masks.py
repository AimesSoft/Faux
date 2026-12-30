"""逐组重新链接；统计实际存在的查询，不将缺失的模组声明作负例。"""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from effects import decode,inspect,queries

base,tools=map(Path,sys.argv[1:]); sources=sorted((base/'std').glob('*.fox'))+sorted((base/'demo/src/game').glob('*.fox'))
mods=sorted(path.stem for path in (base/'demo/src/mods').glob('*.fox'))
hosts=[next(line.split()[1] for line in path.read_text().splitlines() if line.startswith('module ')) for path in sources]
with tempfile.TemporaryDirectory(dir='/tmp',prefix='batchlab-mask-') as folder:
    script=Path(folder)/'script.json';script.write_text('{"frames":0}');exe=Path(folder)/'game.exec'
    for mask in range(1<<len(mods)):
        selected=[name for index,name in enumerate(mods) if mask&(1<<index)]
        art=Path(folder)/'art';subprocess.run([tools/'fauxc','emit',*sources,*[item for name in selected for item in ('--mod',base/'demo/src/mods'/(name+'.fox'))],'-o',art],check=True)
        with exe.open('w') as stream:subprocess.run([tools/'batchdump',art,script,*hosts,'--mods',*selected],stdout=stream,check=True)
        regions=decode(exe);rows=[]
        for name,(_,steps) in regions.items():
            for start,end,site in queries(steps):
                reasons,extra=inspect(regions,name,start,end);rows.append([site,not reasons,not(reasons|extra)])
        print(json.dumps(dict(mask=mask,mods=selected,queries=rows),separators=(',',':')))
