"""独立运行核心形：安全管线装载失败时仍核对参考机和 Lean。"""
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile

from lean import load, normalized, same


def check_query(source, frames):
    initial = [int(value) for value in re.findall(r'spawn\(Cell \{ n:(\d+) \}\)', source)]
    delta = int(re.search(r'cell.n \+= (\d+)', source)[1])
    for number, frame in enumerate(frames, 1):
        values = [value + age * delta for age in range(number, 0, -1) for value in initial]
        entities = [{'id':index, 'Cell':{'n':value}} for index, value in enumerate(values, 1)]
        if frame['entities'] != entities or frame['resources']['out']['n'] != sum(values):
            return False
    return len(frames) == 3


def collect(binary, core, count, start=0):
    with tempfile.TemporaryDirectory(dir='/tmp') as directory:
        work = Path(directory)
        script = work/'script.json'
        script.write_text(json.dumps(dict(frames=3, inputs=[], budget=10000000, fuel=5000000, depth=1024)))
        for seed in range(start, start + count):
            result = subprocess.run([binary, work, str(seed), str(seed+1)], check=True,
                                    env=dict(os.environ, FAUX_EXTENDED='1', FAUX_CHECK_TYPED_VM='1'),
                                    text=True, capture_output=True)
            record = load(result.stdout.splitlines()[0]); outputs = record['outputs']
            row = dict(seed=seed, family=['query','fix','layers'][seed % 3], status=record['class'])
            if 'reject' not in outputs:
                artifacts = [work/Path(name).with_suffix('.json') for name, _ in record['sources']]
                result = subprocess.run([core, script, *artifacts], check=True, text=True, capture_output=True)
                frames = normalized([load(line) for line in result.stdout.splitlines()])
                for engine in ('reference','pipeline'):
                    if engine in outputs:
                        row[engine+'_lean'] = same(normalized(outputs[engine]), frames)
                if 'pipeline' in outputs:
                    row['vm_pipeline'] = outputs['fast'] == {'Ok':None}
                if row['family'] == 'query':
                    row['query_ok'] = check_query(record['sources'][0][1], frames)
                if row['family'] == 'layers':
                    value = (seed // 18) % 997 + 1
                    for name, _ in reversed(record['sources'][1:]):
                        value = {'alpha.fox':value+(seed//18)%17+1, 'beta.fox':value*3, 'gamma.fox':1-value}[name]
                    row['expected'] = value
                    row['order_ok'] = all(frame['resources']['out']['n'] == value for frame in frames)
            print(json.dumps(row, ensure_ascii=False), flush=True)


if __name__ == '__main__':
    collect(*map(Path, sys.argv[1:3]), *map(int, sys.argv[3:]))
