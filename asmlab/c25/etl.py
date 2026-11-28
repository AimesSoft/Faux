"""工作站 WSL 中逐份核验 Windows 事件表列序和主线程计数。"""
import hashlib
import json
import subprocess
import sys
from pathlib import Path

root = Path(sys.argv[1]).resolve()
profile = sys.argv[2]
decoder = Path(sys.argv[3]).resolve()
xperf = '/mnt/c/Program Files (x86)/Windows Kits/10/Windows Performance Toolkit/xperf.exe'
cases = 'math calls fields array patch0 patch1 patch3'.split()
for case in cases:
    stem = profile + '-' + case
    trace = root / (stem + '.etl')
    row = json.loads(trace.with_suffix('.json').read_text())
    data = json.loads(subprocess.check_output([decoder, trace.name, str(row['pid'])], cwd=root))
    dump = root / (stem + '-columns.tmp')
    subprocess.run([xperf, '-i', trace.name, '-o', dump.name, '-a', 'dumper'], cwd=root, check=True, stdout=subprocess.DEVNULL)
    with dump.open(encoding='latin1') as text:
        header = next(line for line in text if line.strip().startswith('Pmc,') and 'InstructionsRetiredFixed' in line)
    dump.unlink()
    columns = [field.strip() for field in header.split(',')][3:]
    assert len(set(columns)) == len(columns) == len(data['counts']), '计数列不符'
    print(json.dumps(dict(**row, tid=data['tid'], slices=data['slices'], missing=data['missing'], lost=data['lost'],
                          events=dict(zip(columns,data['counts'])),sha256=hashlib.sha256(trace.read_bytes()).hexdigest())))
