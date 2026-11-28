"""按完整语义位点对照行效果；缺失、重复或无法解码的位点不计为一致。"""
import json
from pathlib import Path
import subprocess
import sys

artifacts, report = map(Path, sys.argv[1:])
files = sorted(path.resolve() for path in artifacts.glob('*.json'))
formal = Path(__file__).resolve().parents[1]
text = subprocess.check_output(['lake', 'env', 'lean', '--run', 'samples/QueryEffects.lean', *files], cwd=formal, text=True)


def index(items):
    result = {}
    for site, item in items:
        if site in result:
            raise ValueError(f'重复位点：{site}')
        result[site] = item
    return result


def identity(site):
    anchor, op = site.rsplit(':', 1)
    owner, key, path = json.loads(anchor)
    return owner, key, json.dumps(path), int(op)


lean = index(((row['owner'], row['key'], '[]', 0), row) for row in map(json.loads, text.splitlines()))
other = index((identity(row['site']), row) for row in map(json.loads, report.read_text().splitlines()))
if not lean or lean.keys() != other.keys():
    raise ValueError(f'位点集合不同：{lean.keys() ^ other.keys()}')
different = [site for site in sorted(lean) if lean[site]['batch'] != other[site]['batch']]
for site in different:
    print(*site, lean[site], other[site])
print(f'查询 {len(lean)}，一致 {len(lean)-len(different)}，不同 {len(different)}，未比较 0')
