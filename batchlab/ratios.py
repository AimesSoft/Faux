"""按相同行数的中位耗时求倍数；大于一表示 GPU 更快。"""
import csv
import json
from pathlib import Path
from statistics import median
import sys

raw=Path(__file__).parent/'raw'
writer=csv.writer(sys.stdout,lineterminator='\n');writer.writerow(['backend','rows','gpu_ns','native_over_gpu','row_over_gpu','batch_over_gpu'])
for cpu_file,gpu_file in [('m5.csv','m5-wgpu.jsonl'),('batchlab-x86.csv','batchlab-rtx.jsonl')]:
    cpu=list(csv.DictReader((raw/cpu_file).open()));adapter,*rows=map(json.loads,(raw/gpu_file).read_text().splitlines())
    for record in rows[1:]:
        count=record['rows'];cpu_times=[median(float(row[column]) for row in cpu if int(row['rows'])==count) for column in ('native_ns','row_ns','column_ns')]
        modes={name:median(record['ns'][name]) for name in ('dispatch','full')}
        if cpu_file=='m5.csv':
            modes['metal']=median(float(row['wall_ns']) for row in csv.DictReader((raw/'m5-metal.csv').open()) if row['kernel']=='mend' and int(row['rows'])==count)
        for mode,elapsed in modes.items():writer.writerow([adapter['adapter']['device']+' '+mode,count,elapsed,*[round(number/elapsed,5) for number in cpu_times]])
