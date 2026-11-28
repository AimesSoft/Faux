from pathlib import Path
import csv
import json
from statistics import median
import sys

raw=Path(__file__).parent/'raw';writer=csv.writer(sys.stdout,lineterminator='\n');writer.writerow(['platform','query','rows','native_us','row_us','batch_us','resident_us','full_us','upload_us','download_us','native_over_resident','row_over_resident','batch_over_resident','native_over_full','row_over_full','batch_over_full'])
for platform,cpu_file,gpu_file in [('M5','m5','m5'),('RTX','x86','rtx')]:
    cpu=list(csv.DictReader((raw/(cpu_file+'-reduce.csv')).open()));metal=list(csv.DictReader((raw/'m5-reduce-metal.csv').open()))
    for line in (raw/(gpu_file+'-reduce-wgpu.jsonl')).read_text().splitlines()[1:]:
        gpu=json.loads(line);name=gpu['query'];count=gpu['rows'];match=lambda row:row['query']==name and int(row['rows'])==count
        if count==1:continue
        data=list(filter(match,cpu));assert len(data)==11 and all(int(row['sum'])==gpu['sum'] for row in data),'CPU 与 GPU 的总和不同'
        times=[median(float(row[key]) for row in data)/1000 for key in ['native_ns','row_ns','batch_ns']];resident,full,upload,download=[median(gpu['ns'][key])/1000 for key in ['dispatch','full','upload','download']]
        for backend,wall,total,up,down in [(platform+' wgpu',resident,full,upload,download)]+([(platform+' Metal',median(float(row['wall_ns']) for row in filter(match,metal))/1000,None,None,None)] if platform=='M5' else []):
            writer.writerow([backend,name,count,*[round(value,4) if value is not None else '' for value in [*times,wall,total,up,down,*[value/wall for value in times],*[value/total if total else None for value in times]]]])
