"""从本包目录运行。每批都验证校验值；补丁以随机顺序配对。"""
import json
import os
import random
import statistics
import subprocess
from pathlib import Path

base=Path(__file__).resolve().parent
baseline=json.loads((base.parent/'bench/results.json').read_text())
target=Path(os.environ.get('CARGO_TARGET_DIR','/tmp/n7-target'))
crate=Path(os.environ.get('N7_CRATE',base))
subprocess.run(['cargo','build','--locked','--offline','--release'],cwd=crate,env={**os.environ,'CARGO_TARGET_DIR':str(target)},check=True)
def sample(case,count,mode='fast'):
    row=json.loads(subprocess.check_output([target/'release/faux-vm',base/'loads'/f'{case}.exec',str(count),mode]))
    prefix=baseline['checks'][case];cycles,tail=divmod(count,17)
    assert row['total']==(prefix[-1]*cycles+(prefix[tail-1] if tail else 0))%1000003
    return row

report={'count':510,'warmup_units':17,'metric_order':['dispatches','materialized_places','witness_checks','copied_payload_bytes'],'allocation_scope':'计时区间内系统分配及重分配次数，含解释器和运行时；不计装载','copy_scope':'VM 显式值搬运、窗口、返回值、恢复、直接块和世界读写及首次写备份的用户标量负载；每格 8 字节，不含地址、描述符、容器元数据及分配器内部搬移','samples':{},'paired_patches':[]}
cases=['fields','array','query','math','calls','map','tasks','patch0','patch1','patch3']
for case in cases:
    count=report['count'];rows=[sample(case,count) for _ in range(5)];slow=[sample(case,count,'safe') for _ in range(5)];lua={'count':count,'ns':[]}
    for _ in range(5):
        ns,total=map(int,subprocess.check_output(['luajit','-joff','ref.lua',case,str(count)],cwd=base.parent/'bench').split());assert total==rows[0]['total'];lua['ns'].append(ns)
    report['samples'][case]=dict(us=statistics.median(r['ns'] for r in rows)/count/1000,safe_us=statistics.median(r['ns'] for r in slow)/count/1000,lua_us=statistics.median(lua['ns'])/lua['count']/1000,rows=rows,safe_rows=slow)
    report['samples'][case]['per_unit']={key:rows[0]['metrics'][index]/count for index,key in enumerate(report['metric_order'])};report['samples'][case]['per_unit']['allocations']=rows[0]['alloc']/count
    report['samples'][case]['lua_rows']=lua
rng=random.Random(303);order=['patch0','patch1','patch3']
for _ in range(9):
    rng.shuffle(order);report['paired_patches'].append({case:sample(case,510)['ns'] for case in order})
report['copy_scope']='显式的标量负载搬运，包括格窗口、桥接、物化读写、首次分离寄存器；不含 runtime 内部页和堆复制。'
report['witness_scope']='传给 runtime 的已保存路径长度加组件根核验次数；不是 runtime 内部硬件计数。'
Path(os.environ.get('N7_REPORT', base/'results-n7.json')).write_text(json.dumps(report,indent=2)+'\n')
