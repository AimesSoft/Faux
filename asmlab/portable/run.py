import argparse,json,os,random,statistics,subprocess,sys
from pathlib import Path
from emit import modes
from lower import lab,cases
from check import canonical

def binary(arch,name):return Path('/tmp/asmlab-portable-target')/(arch+'-apple-darwin')/'release'/name

def run(which):
    inputs=lab/'build/inputs';raw=lab/'raw';seed=41093; rng=random.Random(seed);rows=[]
    count=20400;checks=json.loads((lab.parent/'bench/results.json').read_text())['checks']
    if which=='check':
        for case in cases:(inputs/(case+'.canon')).write_text(canonical(case))
        jobs=[(arch,mode,case) for arch in ('aarch64','x86_64') for mode in modes for case in cases];rng.shuffle(jobs)
        for arch,mode,case in jobs:
            cmd=['arch','-x86_64' if arch=='x86_64' else '-arm64',binary(arch,'lab-check'),inputs/(case+'.exec'),inputs/(case+'.canon')];proc=subprocess.run(cmd,env=dict(os.environ,ASM_MODE=mode),stdout=subprocess.PIPE,text=True,check=True)
            rows.append(dict(arch=arch,case=case,mode=mode,results=[json.loads(line) for line in proc.stdout.splitlines()]))
    else:
        for trial in range(9):
            jobs=[(case,mode) for case in cases for mode in (*modes,'vm','tuned','lua')];rng.shuffle(jobs)
            for case,mode in jobs:
                cmd=['luajit','-joff',lab.parent/'bench/ref.lua',case,str(count)] if mode=='lua' else [binary('aarch64','faux-vm'),inputs/(case+'.exec'),str(count)]
                proc=subprocess.run(cmd,env=dict(os.environ,ASM_MODE=mode),text=True,capture_output=True,check=True)
                if mode=='lua': ns,total=map(int,proc.stdout.split());ins=cyc=None
                else:
                    result=json.loads(proc.stdout);ns,total=result['ns'],result['total'];_,ins,cyc=proc.stderr.splitlines()[-1].split();ins=int(ins);cyc=int(cyc)
                assert total==checks[case][-1]*(count//17)%1000003,(case,mode,total)
                rows.append(dict(trial=trial,case=case,mode=mode,ns=ns,count=count,ins=ins,cycles=cyc,total=total))
            print(trial,flush=True)
            (raw/'portable-time-serial.json').write_text(json.dumps(dict(seed=seed,max_active_samples=1,rows=rows)))
    if which=='check':(raw/'portable-check.json').write_text(json.dumps(dict(seed=seed,rows=rows)))

if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('action',choices=['check','time']);run(parser.parse_args().action)
