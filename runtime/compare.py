import json
import os
import statistics
import subprocess
from pathlib import Path

here = Path(__file__).resolve().parent
target = Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/N8-target'))
env = dict(os.environ, CARGO_TARGET_DIR=str(target))
subprocess.run(['cargo', 'build', '--release', '--locked', '--offline', '--examples'], cwd=here, env=env, check=True)
count = 15300
for name, size in dict(fields=512, array=512, map=640, query=512, steady=64, hits=512, numbers=512, insert=128).items():
    script = here.parent/'bench/ref.lua' if name in ('fields','array','map','query') else here/'examples/steady.lua'
    batches, lua = [], []
    for _ in range(5):
        args = [name, str(count)]
        sample = list(map(int, subprocess.check_output([target/'release/examples/kernels', *args]).split()))
        baseline = list(map(int, subprocess.check_output(['luajit','-joff',script,*args]).split()))
        assert sample[1] == baseline[1] and sample[2:] == [dict(query=count+512, steady=1).get(name,0),0]
        batches.append(sample)
        lua.append(baseline)
    def median(group):
        return statistics.median(row[0] for row in group)/count/size
    print(json.dumps(dict(kernel=name, count=count, operations=size, batches=batches, lua=lua, ns_op=median(batches), lua_ns_op=median(lua))),flush=True)
