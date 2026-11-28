"""逐进程记录 M5 四类槽；每个样本独立持锁。"""
import gzip
import json
import random
import subprocess
import sys
import xml.etree.ElementTree as xml
from pathlib import Path

lab = Path(__file__).resolve().parents[1]
cases = 'math calls fields array patch0 patch1 patch3'.split()
checks = json.loads((lab.parent/'bench/results.json').read_text())['checks']
root = Path(sys.argv[1]).resolve()
root.mkdir(exist_ok=True)
order = random.Random(254)
for trial in range(3):
    order.shuffle(cases)
    for case in cases:
        stem = root/f'{trial}-{case}'
        trace = str(stem)+'.trace'
        output = str(stem)+'.json'
        subprocess.run(['flock','/tmp/faux-pmu.lock','xcrun','xctrace','record','--template','CPU Counters',
                        '--output',trace,'--env','ASM_MODE=proved','--target-stdout',output,'--launch','--',
                        '/tmp/asmlab-portable-target/aarch64-apple-darwin/release/faux-vm',
                        lab/'build/inputs'/f'{case}.exec','204000'],check=True,stdout=sys.stderr)
        record, = [line for line in Path(output).read_text().splitlines() if line.startswith('{')]
        result = json.loads(record)
        assert result['total'] == checks[case][-1]*12000%1000003, '结果不同'
        data = subprocess.check_output(['xcrun','xctrace','export','--input',trace,'--xpath',
                    '/trace-toc/run[@number="1"]/data/table[@schema="CounterMetricByThread"]'])
        Path(str(stem)+'.xml.gz').write_bytes(gzip.compress(data))
        tree = xml.fromstring(data)
        nodes = {node.attrib['id']:node for node in tree.iter() if 'id' in node.attrib}
        times = [0.0]*4
        total = 0
        for row in tree.iter('row'):
            def field(tag):
                node = row.find(tag)
                return nodes[node.attrib['ref']] if 'ref' in node.attrib else node
            if 'Main Thread' not in field('thread').attrib['fmt'] or 'faux-vm (' not in field('process').attrib['fmt']:
                continue
            values = list(map(int,field('uint64-array').text.split()))
            assert len(values)==4, '槽指标数不符'
            if not sum(values): continue
            ns = int(field('duration').text)
            total += ns
            for index,value in enumerate(values): times[index] += ns*value/sum(values)
        assert total, '没有主线程样本'
        print(json.dumps(dict(case=case,trial=trial,sampled_ns=total,pct=[100*t/total for t in times],**result)),flush=True)
