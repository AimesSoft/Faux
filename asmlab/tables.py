"""由原始样本重建各组中位数与成功路径静态指令数。"""
import json
from statistics import median
from lower import cases,lab
from core import generate,variants

raw=lab/'raw'; data=json.loads((raw/'timing.json').read_text()); count=data['count']; rows=data['rows']; output=['# 实测附表','同一组的九进程中位数。空值表示没有读取该计数器。']; order=['selected','lua','vm','match','tail',*filter(lambda mode:mode!='selected',variants)]
def table(title,heads,body):
    output.extend(['','## '+title,'','| '+' | '.join(heads)+' |','|'+'---|'*len(heads)])
    for row in body:output.append('| '+' | '.join(map(str,row))+' |')
for field,title,scale in [('ns','微秒/工作单元',1000),('instructions','退休指令/工作单元',1),('cycles','进程周期/工作单元',1)]:
    body=[]
    for mode in order:
        values=[]
        for case in cases:
            sample=[row[field] for row in rows if (row['case'],row['mode'])==(case,mode)];assert len(sample)==9
            values.append('—' if sample[0] is None else f'{median(sample)/count/scale:.3f}')
        body.append([mode,*values])
    table(title,['配置',*cases],body)
micro=json.loads((raw/'handlers.json').read_text());body=[]
for name,mode in sorted({(row['name'],row['mode']) for row in micro}):
    sample=[row for row in micro if (row['name'],row['mode'])==(name,mode)]
    body.append([name,mode,*[f'{median(row[field]/row["n"] for row in sample):.3f}' for field in ('ns','instructions','cycles')]])
table('处理段串接；含入口、出口及循环摊销',['操作','分派','ns/项','指令/项','周期/项'],body)
def costs(mode):
    asm,images=generate(mode); costs={}
    for _,_,_,stream,faults in images.values():
        for pc,_,_,op in faults:
            if op=='Exit':continue
            lines=asm.split(f'L_{mode}_{stream[pc]}:\n')[1].split('\n'); costs[op]=lines.index('br x17')+1
    return costs
simple=costs('direct'); fused=costs('fused')['Step'];table('正常出口机器指令（包括下次分派）',['处理段','指令数'],sorted(simple.items())+[['四段合计',sum(simple[key] for key in ('Add','Back','Less','Branch'))],['Step',fused]])
demo=json.loads((raw/'demo.json').read_text());table('双模组连续序列，不重叠贪心覆盖',['前 K','覆盖原指令','节省分派占比'],[[key,*[f'{frac:.2%}' for frac in rates]] for key,rates in demo['curve'].items()]);(lab/'测量表.md').write_text('\n'.join(output)+'\n')
