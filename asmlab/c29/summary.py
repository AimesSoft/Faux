"""从独立进程样本重算表格；缺轮或重复不能算入验收。"""
import json, sys
from pathlib import Path
from statistics import geometric_mean, median

cases='math calls fields array patch0 patch1 patch3'.split()
for filename in sys.argv[1:]:
    rows=[json.loads(line) for line in Path(filename).read_text().splitlines()]
    modes=['proved','threaded']+(['early'] if 'x86_64' in filename else [])
    expected={(case,mode,trial) for case in cases for mode in modes for trial in range(11)}
    keys={(row['case'],row['mode'],row['trial']) for row in rows}
    if keys!=expected or len(rows)!=len(keys):raise ValueError('轮次缺失或重复')
    print(filename);samples={}
    for case in cases:
        cells=[]
        for mode in modes:
            values=[row['ns']/1000/row['count'] for row in rows if (row['case'],row['mode'])==(case,mode)]
            mid=median(values);samples[case,mode]=mid;mad=median(abs(value-mid) for value in values)
            cells.append(f'{mid:.3f} ± {mad:.3f}')
        print('|'+case+'|'+'|'.join(cells)+'|')
    for mode in modes[1:]:
        ratios={case:samples[case,mode]/samples[case,'proved'] for case in cases}
        worst=max(ratios,key=ratios.get);speed=1/geometric_mean(ratios.values());regress=ratios[worst]-1
        print(f'{mode}: 几何平均速度 {100*(speed-1):+.2f}%，最差 {worst} 耗时 {100*regress:+.2f}%，保留：{speed>=1.03 and regress<=0.02}')
