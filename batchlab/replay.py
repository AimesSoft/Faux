"""在暂存列上试算；失败只重跑当前批，比较 exec 的语义位点和收费记录。"""
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

minimum,maximum=-(1<<31),(1<<31)-1
node='["trial::calc","sum",[{"layer":0,"patch":{"pkg":"trial","name":"arith"}}]]'
def evaluate(values,budget,fuel,width,dispatch=None):
    committed=[];charges=[];restarts=0
    for start in range(0,len(values),width):
        chunk=values[start:start+width];added=[value+1 for value in chunk]
        if dispatch:
            proposed,failed=dispatch(chunk)
        else:
            failed=any(value>maximum for value in added) or 0 in chunk
            proposed=[] if failed else [int(next_value/value) for next_value,value in zip(added,chunk)]
        if failed or min(budget,fuel)<len(chunk):
            restarts+=1
            for value in chunk:
                if value==maximum: kind,site='Overflow',node+':0'
                elif value==0: kind,site='DivideZero','divide:0'
                elif not budget: kind,site='Abandoned','again:0'
                elif not fuel: kind,site='FuelExhausted','again:0'
                else:
                    budget-=1;fuel-=1;charges.append((budget,fuel));continue
                return [],(kind,1,0,site),charges,restarts
            raise AssertionError('重跑没有复现异常')
        committed.extend(proposed)
        for _ in chunk: budget-=1;fuel-=1;charges.append((budget,fuel))
    return committed,None,charges,restarts

def oracle(values,budget,fuel):
    config=dict(session='batch',entry='main',layouts={'i32':'I32','bool':'Bool'},resources={},components={'HP':'i32'},
                installed=[[row,'HP',value] for row,value in enumerate(values,1)],before_resume=None,budget=budget,fuel=fuel)
    code='''region main {"signature":{"params":[],"result":"i32"},"slots":{"q":{"Cursor":"HP"},"p":{"Inout":"i32"},"v":{"Value":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"}},"owner":"trial","lower":null}
init:0 - Int ["one",1]
init:1 - Open ["q","HP"]
each:0 - Row ["p","q","end:0"]
each:1 ! Read ["v","p"]
NODE:0 ! Numeric ["n","Add","v","one"]
divide:0 ! Numeric ["n","Div","n","v"]
write:0 ! Write ["p","n"]
again:0 ! Back "each:0"
end:0 - Return "one"
'''.replace('NODE',node)
    with tempfile.NamedTemporaryFile(dir='/tmp',mode='w') as stream:
        stream.write(json.dumps(config)+'\n'+code);stream.flush(); trace=subprocess.check_output([sys.argv[1],stream.name],text=True)
    charges=[tuple(map(int,parts)) for parts in re.findall(r'Charge trial (\d+)/(\d+)',trace)]
    fault=re.search(r'^(\d+)\.(\d+) (\S+) .* ! (\w+) owner=',trace,re.M)
    if fault:
        frame,segment,site,kind=fault.groups(); assert 'rollback 1' in trace
        return [],(kind,int(frame),int(segment),site),charges
    return list(map(int,re.findall(r'write:0 Write (-?\d+)',trace))),None,charges

def suite():
 for width in [1,4,16]:
    for offset in range(9):
        for case in ['正常','溢出','除零','燃料','预算','故障竞争']:
            values=[2,-1,5]*3; budget=fuel=10
            if case=='溢出':values[offset]=maximum
            if case=='除零':values[offset]=0
            if case=='燃料':fuel=offset
            if case=='预算':budget=offset
            if case=='故障竞争':values[offset]=0;values[-1]=maximum;fuel=offset
            yield width,offset,case,values,budget,fuel

if __name__=='__main__':
    for width,offset,case,values,budget,fuel in suite():
        output,fault,charges,restarts=evaluate(values,budget,fuel,width)
        assert (output,fault,charges)==oracle(values,budget,fuel),(case,offset,fault)
        print(json.dumps(dict(width=width,offset=offset,case=case,fault=fault,restarts=restarts,output=output,charges=charges),ensure_ascii=False))
