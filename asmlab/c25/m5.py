"""核对完整的两组窗口；每个比值只使用同一次采样的事件。"""
import json
import sys
from itertools import product
from pathlib import Path
from statistics import median

cases = 'math calls fields array patch0 patch1 patch3'.split()
modes = ('proved', 'tuned', 'vm')
path = Path(sys.argv[1])
if not path.stat().st_size:
    sys.exit('M5 原始计数尚未写入')
rows = json.loads(path.read_text())['rows']
samples = {(row['case'], row['mode'], row['group'], row['trial']): row for row in rows}
assert len(samples) == len(rows) and set(samples) == set(product(cases, modes, range(2), range(5))), '采样不完整或重复'
for case, mode, group in product(cases, modes, range(2)):
    measures = {}
    for trial in range(5):
        row = samples[case, mode, group, trial]
        assert row['count'] == 204000, '工作单元数不符'
        events = row['events']
        values = {event + '/unit': value / row['count'] for event, value in events.items()}
        values['IPC'] = events['INST_ALL'] / events['CORE_ACTIVE_CYCLE']
        for event, value in events.items():
            if 'MISPRED' in event or 'MISS_' in event:
                values[event + '/kInst'] = value * 1000 / events['INST_ALL']
        for key, value in values.items():
            measures.setdefault(key, []).append(value)
    print(json.dumps(dict(case=case, mode=mode, group=group, median_mad={
        key: [median(values), median(abs(value-median(values)) for value in values)]
        for key, values in measures.items()})))
