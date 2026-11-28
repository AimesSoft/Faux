import csv
import json
from pathlib import Path

from variants import CASES, MODES, PAIRS


def read(path):
    return json.loads(Path(path).read_text())


def volume():
    census=read('census.json')
    families=read('families/results.json')
    groups={}
    for row in csv.DictReader(open('nodes.csv')):
        groups.setdefault(row['name'],{})[row['key']]=row
    output={}
    for scope in ('all','anchor','call','boundary'):
        output[scope]={}
        for mode in MODES[2:]:
            actual=estimated=versions=fragments=missing=0
            for name,rows in groups.items():
                unit=census['text_bytes'].get(name,census['extrapolated_bytes_per_node']*len(rows))/len(rows)
                keys={key for key,row in rows.items() if scope=='all' or scope=='anchor' and row['anchor']=='True' or
                      scope=='call' and row['kind']=='apply' or scope=='boundary' and row['boundary']=='True'}

                def model(selection):
                    edges=set()
                    loop_nodes=0
                    loop_versions=0
                    for key in selection:
                        row=rows[key]
                        if row['boundary']=='True':
                            continue
                        if mode=='dedicated':
                            loop_nodes+=len(rows)
                            loop_versions+=1
                            continue
                        if mode=='hybrid' and row['outer']:
                            loop_nodes+=int(row['nest_nodes'])
                            loop_versions+=1
                            key=row['outer']
                        while rows[key]['parent']:
                            parent=rows[key]['parent']
                            edges.add((parent,key))
                            key=parent
                    return loop_versions+len(edges),unit*(loop_nodes+sum(int(rows[parent]['subtree'])-int(rows[key]['subtree']) for parent,key in edges))

                ideal_count,ideal_bytes=model(keys)
                if name in families:
                    measured=families[name][mode][scope]
                    available=keys-set(measured['missing'])
                    partial_count,partial_bytes=model(available)
                    actual+=measured['extra_bytes']
                    estimated+=ideal_bytes-partial_bytes
                    versions+=measured['extra_open_versions']+ideal_count-partial_count
                    fragments+=measured['extra_fragments']+ideal_count-partial_count
                    missing+=len(measured['missing'])
                else:
                    versions+=ideal_count
                    fragments+=ideal_count
                    estimated+=ideal_bytes
                    missing+=len(keys)
            output[scope][mode]=dict(base=census['estimated_base'],measured_extra=actual,
                estimated_extra=estimated,estimated_ratio=1+(actual+estimated)/census['estimated_base'],
                extra_open_versions=versions,fragments_including_measured_originals=fragments,unmeasured_sites=missing)
    Path('volume.json').write_text(json.dumps(output,indent=2))


def tables():
    fields=['case','site','N','stage','status','processes','sealed_ns','ideal_ns']
    for mode in MODES[2:]:
        fields.extend([mode+'_ns',mode+'_delta_ns',mode+'_delta_MAD_ns',mode+'_ratio'])
    with open('comparisons.csv','w') as stream:
        writer=csv.DictWriter(stream,fields)
        writer.writeheader()
        for case,(_,_,key) in CASES.items():
            for count in (['source'] if case in PAIRS else ['10','1000','100000']):
                for stage,directory in [('function','timed'),('session','variants')]:
                    folder=Path(directory)/case/count
                    row=dict(case=case,site='+'.join(k for k,_ in PAIRS[case]) if case in PAIRS else key,N=count,stage=stage)
                    if case=='array' and count=='100000':
                        row['status']='按源码算术预检：累加溢出，无正常完成样本'
                    elif (folder/'time.json').exists():
                        data=read(folder/'time.json')
                        row.update(status='完成',processes=len(read(folder/'raw.json')),
                                   sealed_ns=round(data['sealed']['ns'][0],2),ideal_ns=round(data['ideal']['ns'][0],2))
                        for mode in MODES[2:]:
                            entry=data[mode]
                            for suffix,value in [('ns',entry['ns'][0]),('delta_ns',entry['delta'][0]),('delta_MAD_ns',entry['delta'][1]),('ratio',entry['ratio'])]:
                                row[mode+'_'+suffix]=round(value,5)
                    else:
                        row['status']='无完整计时样本'
                    writer.writerow(row)


if __name__=='__main__':
    volume()
    tables()
