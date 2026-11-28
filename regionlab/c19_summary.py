import csv
import json
from collections import defaultdict
from pathlib import Path
from statistics import median


def summarize():
    groups=defaultdict(list)
    for arch,paths in [('arm',['c19-arm.jsonl','c19-budgets-arm.jsonl']),('x86',['c19-typed-x86.jsonl'])]:
        for path in map(Path,paths):
            if not path.exists():continue
            for line in path.read_text().splitlines():
                row=json.loads(line);assert row['fault'] is None
                times={mode:median(samples[1:] or samples) for mode,samples in row['samples'].items()}
                for mode,time in times.items():
                    if mode=='ideal':continue
                    for ref in ['ideal']+({'regs':['cap50'],'fact':['regs']}.get(mode,[])):
                        base=times[ref];groups[arch,row['case'],row['count'],mode,ref].append((row['repeat'],base,time,time-base,time/base))
    fields=['arch','case','n','mode','ref','processes','ref_ns','ns','delta_ns','mad_ns','ratio'];output=[]
    for key,samples in groups.items():
        if len(samples)!=3:continue
        repeats,base,time,delta,ratio=zip(*samples);assert set(repeats)=={0,1,2};middle=median(delta)
        output.append(dict(zip(fields,[*key,3,median(base),median(time),middle,median(abs(value-middle) for value in delta),median(ratio)])))
    with open('c19-paired.csv','w') as dest:
        writer=csv.DictWriter(dest,fieldnames=fields);writer.writeheader();writer.writerows(output)
    for arch in ['arm','x86']:
        for count in [10,1000,100000]:
            for mode,ref in [('whole','ideal'),('cap10','ideal'),('cap25','ideal'),('cap50','ideal'),('cap100','ideal'),('regs','cap50'),('fact','regs')]:
                subset=[r for r in output if (r['arch'],r['n'],r['mode'],r['ref'])==(arch,count,mode,ref)]
                if len(subset)==6:print(arch,count,mode,ref,round(median(r['delta_ns'] for r in subset)),round(median(r['ratio'] for r in subset),4))


if __name__=='__main__':summarize()
