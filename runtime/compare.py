import json
import os
import statistics
import subprocess
from pathlib import Path

here = Path(__file__).resolve().parent
target = Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/N3-target'))
env = dict(os.environ, CARGO_TARGET_DIR=str(target))
subprocess.run(['cargo', 'build', '--release', '--offline', '--example', 'kernels'], cwd=here, env=env, check=True)
samples = json.loads((here.parent / 'bench/results.json').read_text())['samples']
for name, operations in [('fields', 512), ('array', 512), ('map', 640), ('query', 512)]:
    count = 1530
    batches = [list(map(int, subprocess.check_output([target/'release/examples/kernels', name, str(count)]).split())) for _ in range(5)]
    lua = samples[name]['LuaJIT 关']
    if Path('/opt/homebrew/bin/luajit').exists():
        _, checksum = subprocess.check_output(['/opt/homebrew/bin/luajit', '-joff', here.parent/'bench/ref.lua', name, str(count)]).split()
        assert all(batch[1] == int(checksum) for batch in batches)
    assert all(batch[2:] == ([512 + count, 0] if name == 'query' else [0, 0]) for batch in batches)
    print(json.dumps(dict(kernel=name, count=count, batches=batches, ns_op=statistics.median(row[0] for row in batches)/count/operations, lua_ns_op=statistics.median(lua['ns'])/lua['count']/operations), ensure_ascii=False), flush=True)
