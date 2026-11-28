"""记录两种字段处理段的进程计数及主线程槽比例。"""
import gzip,json,random,re,subprocess,sys
import xml.etree.ElementTree as xml
from pathlib import Path

binary,pack,out=map(lambda arg:Path(arg).resolve(),sys.argv[1:])
out.mkdir(exist_ok=True);count=204000
expected=json.loads((pack/'results.json').read_text())['checks']['fields'][-1]*12000%1000003
order=['proved','threaded'];rng=random.Random(2930)
for trial in range(3):
    rng.shuffle(order)
    for mode in order:
        stem=out/f'{trial}-{mode}';trace=stem.with_suffix('.trace');log=stem.with_suffix('.log')
        subprocess.run(['flock','/tmp/faux-pmu.lock','xcrun','xctrace','record','--template','CPU Counters','--output',trace,'--env','ASM_MODE='+mode,'--target-stdout',log,'--launch','--',binary,pack/'inputs/fields.exec',str(count)],stdout=sys.stderr,check=True)
        text=log.read_text();record=json.loads(next(line for line in text.splitlines() if line.startswith('{')))
        if record['total']!=expected:raise ValueError('剖析结果不同')
        instructions,cycles=map(int,re.findall(r'计数 (\d+) (\d+)',text)[-1]);data=subprocess.check_output(['xcrun','xctrace','export','--input',trace,'--xpath','/trace-toc/run[@number="1"]/data/table[@schema="CounterMetricByThread"]']);stem.with_suffix('.xml.gz').write_bytes(gzip.compress(data))
        tree=xml.fromstring(data);nodes={node.get('id'):node for node in tree.iter() if node.get('id')};times=[0.0]*4;total=0
        for row in tree.iter('row'):
            def field(tag):
                node=row.find(tag);return nodes[node.attrib['ref']] if 'ref' in node.attrib else node
            if 'Main Thread' not in field('thread').attrib['fmt'] or 'faux-vm (' not in field('process').attrib['fmt']:continue
            values=list(map(int,field('uint64-array').text.split()));duration=int(field('duration').text)
            if len(values)!=4:raise ValueError('槽类别不匹配')
            if not sum(values):continue
            total+=duration
            for index,value in enumerate(values):times[index]+=duration*value/sum(values)
        if not total:raise ValueError('没有主线程样本')
        print(json.dumps(dict(trial=trial,mode=mode,count=count,instructions=instructions,cycles=cycles,pct=[100*value/total for value in times],sampled_ns=total,**record)),flush=True)
