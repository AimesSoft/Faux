import csv
import json
from pathlib import Path
from statistics import median

from c19 import CASES


def cells(arch):
    source=Path('c19-arm.jsonl' if arch=='arm' else 'c19-typed-x86.jsonl')
    def rows(file):return [json.loads(line) for line in file.read_text().splitlines()]
    previous={(row['case'],row['count'],row['repeat']):row for row in rows(source)}
    paths=[Path(f'c19-clock-{arch}.jsonl'),Path(f'c19-clock-large-{arch}.jsonl')]; images=json.loads(Path(f'c19-pack-{arch}.json').read_text())['images']; groups={}
    if arch=='arm':
        paths.append(Path('c19-clock-compact-arm.jsonl'));images['compact']=dict(selected=[],**json.loads(Path('c19-compact-arm.json').read_text()))
    for file in paths:
        for row in rows(file):
            key=row['case'],row['count'],row['repeat'];prior=previous[key]
            assert all(row[field]==prior[field] for field in ('fault','hits','state')) and row['fault'] is None,key
            for label,samples in row['samples'].items():
                if label=='clock-ideal':continue
                def value(data):return median(data[1:] or data)
                base=value(row['samples']['clock-ideal']);time=value(samples);bucket=groups.setdefault((label[6:],*key[:2]),{});assert key[2] not in bucket;bucket[key[2]]=(time-base,time/base)
    result=[];curve=[]
    modes=['compact','prefix2','prefix5','path'] if arch=='arm' else ['whole','prefix2','prefix4','path']
    for cap,mode in zip((110,125,150,200),modes):
        image=images[mode];relative=image['text']/images['sealed']['text'];assert relative<=cap/100
        for count in (10,1000,100000):
            subset=[]
            for case in CASES:
                repeats=groups[mode,case,count];assert set(repeats)=={0,1,2}
                delta,ratio=zip(*repeats.values());middle=median(delta);mad=median(abs(value-middle) for value in delta)
                record=(arch,cap,case,count,middle,mad,median(ratio));result.append(record);subset.append(record)
            curve.append((arch,cap,relative,image['file']/images['sealed']['file'],len(image['selected']),count,*[median(record[index] for record in subset) for index in (4,5,6)]))
    return result,curve


if __name__=='__main__':
    results=[cells(arch) for arch in ('arm','x86')]
    for index,(suffix,header) in enumerate([('paired','arch,cap,case,n,delta_ns,mad_ns,ratio'),('curve','arch,cap,text_ratio,file_ratio,covered,n,delta_ns,median_cell_mad_ns,ratio')]):
        with Path(f'c19-clock-{suffix}.csv').open('w') as file:
            writer=csv.writer(file);writer.writerow(header.split(','))
            for result in results:writer.writerows(result[index])
