"""每个样本独立进程，同轮打乱负载和配置；时钟均包在进程内。"""
import argparse,json,os,random,subprocess
from core import variants,followup
from lower import cases,lab
parser=argparse.ArgumentParser()
parser.add_argument('--followup',action='store_true')
parser.add_argument('--output')
parser.add_argument('--seed',type=int,default=4817)
args=parser.parse_args()
count=2040; rounds=9; rng=random.Random(args.seed); rows=[]
binary='/tmp/asmlab-target/release/faux-vm'; checks=json.loads((lab.parent/'bench/results.json').read_text())['checks']
focused=args.followup
mode_list=['selected',*followup,'vm','lua'] if focused else [*variants,'match','tail','vm','lua']
output=args.output or ('timing-followup.json' if focused else 'timing.json')
assert output==os.path.basename(output), '输出必须是 raw 下的文件名'
for trial in range(rounds):
    order=[(case,mode) for case in cases for mode in mode_list];rng.shuffle(order)
    for case,mode in order:
        cmd=['luajit','-joff',lab.parent/'bench/ref.lua',case,str(count)] if mode=='lua' else [binary,lab/'build/inputs'/f'{case}.exec',str(count)]
        proc=subprocess.run(cmd,env=dict(os.environ,ASM_MODE=mode),capture_output=True,text=True,check=True)
        if mode=='lua':ns,total=map(int,proc.stdout.split());ins=cycles=None
        else:
            result=json.loads(proc.stdout);ns=result['ns'];total=result['total'];_,ins,cycles=proc.stderr.splitlines()[-1].split();ins=int(ins);cycles=int(cycles)
        assert total==checks[case][-1]*(count//17)%1000003,(case,mode,total)
        rows.append(dict(trial=trial,case=case,mode=mode,ns=ns,total=total,instructions=ins,cycles=cycles))
    (lab/'raw'/output).write_text(json.dumps(dict(count=count,seed=args.seed,rows=rows),indent=1));print(trial,flush=True)
