import csv
import json
from pathlib import Path
from statistics import median

from c19 import CASES


def collect(arch):
    source='c19-arm.jsonl' if arch=='arm' else 'c19-typed-x86.jsonl'
    def load(paths):
        result={}
        for path in paths:
            for line in Path(path).read_text().splitlines():
                row=json.loads(line); key=row['case'],row['count'],row['repeat']
                assert key not in result and row['fault'] is None and row['hits']>0,key
                result[key]=row
        return result
    original=load([source]); path=load([f'c19-path-{arch}.jsonl',f'c19-path-large-{arch}.jsonl']); assert path.keys()==original.keys() and len(path)==54
    for key,row in path.items():assert (row['hits'],row['state'])==(original[key]['hits'],original[key]['state']),key
    cells={}; output=[]
    for mode,table in [('whole',original),('path',path)]:
        for case in CASES:
            for count in (10,1000,100000):
                delta=[];ratio=[]
                for repeat in range(3):
                    times=table[case,count,repeat]['samples'];base,test=[median(times[label][1:] or times[label]) for label in ('ideal',mode)]
                    delta.append(test-base);ratio.append(test/base)
                change=median(delta); mad=median(abs(item-change) for item in delta); cells[mode,case,count]=change
                output.append((arch,case,count,mode,change,mad,median(ratio)))
    images=json.loads(Path(f'c19-pack-{arch}.json').read_text())['images']; curves=[]
    for metric in ('text','file'):
        for cap in (110,125,150,200):
            fits=[value for key,value in images.items() if key!='sealed' and 100*value[metric]<=cap*images['sealed'][metric]]
            if not fits:curves.append((arch,metric,cap,None,0,None,None,None));continue
            best=max(fits,key=lambda img:len(img['selected'])); curves.append((arch,metric,cap,best[metric]/images['sealed'][metric],len(best['selected']),*(median(cells['path' if case in best['selected'] else 'whole',case,count] for case in CASES) for count in (10,1000,100000))))
    return output,curves


if __name__=='__main__':
    results=[collect(arch) for arch in ('arm','x86')]
    for index,(name,header) in enumerate([('paired','arch,case,count,mode,delta_ns,mad_ns,ratio'),('curve','arch,metric,cap_percent,ratio,covered,delta10_ns,delta1000_ns,delta100000_ns')]):
        with Path(f'c19-path-{name}.csv').open('w') as file:
            rows=csv.writer(file);rows.writerow(header.split(','))
            for result in results:rows.writerows(result[index])
