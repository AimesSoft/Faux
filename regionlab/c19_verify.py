import json
from pathlib import Path

from c19 import CASES


def read(path,modes):
    records={}
    for line in Path(path).read_text().splitlines():
        row=json.loads(line);key=row['case'],row['count'],row['repeat'];assert key not in records
        expected={'drift':key[1],'advance_tide':key[1],'harvest':key[1],'nearest_mote':1,'shelter_at':1}
        if key[0] in expected:assert row['hits']==expected[key[0]],key
        assert row['fault'] is None and set(row['samples'])==modes,key
        assert all(len(values)=={10:5,1000:2,100000:1}[key[1]] for values in row['samples'].values()),key
        records[key]=(row['hits'],row['state'])
    assert set(records)=={(case,count,repeat) for case in CASES for count in (10,1000,100000) for repeat in range(3)},'配对矩阵不完整'
    return records


if __name__=='__main__':
    small={'ideal','whole'};coarse={'ideal','cap10','cap25','cap50','cap100','regs','fact'}
    assert read('c19-arm.jsonl',small)==read('c19-budgets-arm.jsonl',coarse)==read('c19-typed-x86.jsonl',small|coarse),'命中数或状态摘要不符'
    assert json.loads(Path('c19-faults-arm.json').read_text())==json.loads(Path('c19-typed-faults-x86.json').read_text()),'故障四元组不符'
    print('双机六函数、三档查询规模、每格三个进程的状态及命中数一致；低预算故障四元组一致。')
