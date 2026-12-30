"""复用快照的原生验收调度；两份驱动分别调用原生入口和 VM 公开会话。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile


def replace(source, old, new):
    assert source.count(old) == 1, old
    return source.replace(old, new)


def build(root, target):
    src = (root/'native/src/bin/program.rs').read_text()
    marker = '    let artifacts = modules'
    src = replace(src, marker, '''    let hosts = std::env::var("FAUX_HOST_COUNT").unwrap().parse::<usize>().unwrap();
'''+marker)
    src = src.replace('artifacts.clone(), modules.len()', 'artifacts.clone(), hosts').replace('artifacts, modules.len()', 'artifacts, hosts')
    driver = root/'fuzz/mutation-runner'
    directory = driver/'src/bin'
    directory.mkdir(parents=True, exist_ok=True)
    (directory/'mutation-native.rs').write_text(src)
    begin = src.index('    let image = if mode')
    end = src.index('    let meter =', begin)
    vm = src[:begin]+'''    let code = faux_vm::compile(program)?;
    let mut native = code.simulation();
    let mut oracle = Oracle::new(program)?;
    let convert = |e:faux_vm::Failure| ExecutionFault{kind:e.kind,frame:e.frame,segment:e.segment,site:e.site};
'''+src[end:]
    for old, new in [
        ('native.root(&target, script.budget, script.fuel)', 'native.root::<true>(&target, meter())?.map_err(convert)'),
        ('native.step(&systems, input, script.budget, script.fuel)', 'native.step::<true>(&systems, input, meter())?.map_err(convert)'),
        ('native.views(&views, script.budget, script.fuel)', 'native.present::<true>(&views, *actual.as_ref().unwrap(), meter())?.into_iter().map(convert).collect::<Vec<_>>()'),
        ('native.resource(name)', 'native.resources()[name].clone()'),
        ('native.events !=', 'native.events() !='),
        ('"native_regions":image.symbols.len(),"interpreted_segments":native.interpreted_segments,', ''),
    ]:
        vm = replace(vm, old, new)
    (directory/'mutation-vm.rs').write_text(vm)
    (driver/'Cargo.toml').write_text('''[package]
name="mutation-runner"
version="0.1.0"
edition="2024"
[dependencies]
faux-exec={path="../../exec"}
faux-native={path="../../native"}
faux-pipeline={path="../../pipeline"}
faux-vm={path="../../vm"}
serde_json="1"
''')
    subprocess.run(['cargo','build','--offline','--release','-j2'], cwd=driver,
                   env=dict(os.environ, CARGO_TARGET_DIR=str(target.parent)),check=True)


def main():
    parser = argparse.ArgumentParser()
    for name in ('snapshot','target','corpus','report'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--workers', type=int, default=3)
    parser.add_argument('--timeout', type=int, default=240)
    args = parser.parse_args(); build(args.snapshot,args.target)
    compiler = args.target/'fauxc'
    def invoke(command, **options):
        return subprocess.run(command,capture_output=True,text=True,timeout=args.timeout,**options)
    def run(script):
        case=script.parent; files=[case/'host.fox',*sorted(case.glob('mod_*.fox'))]; row={'case':str(case.relative_to(args.corpus))}
        flags=[files[0],*(item for mod in files[1:] for item in ('--mod',mod))]; libs=[args.snapshot/'std/core.fox',args.snapshot/'std/shell.fox']
        if invoke([compiler,*libs,*flags]).returncode:
            return dict(row,source='拒绝')
        if not invoke([compiler,*flags]).returncode: libs=[]
        with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
            out=Path(tmp); emitted=invoke([compiler,'emit',*libs,*flags,'-o',out]);emitted.check_returncode()
            p=argparse.ArgumentParser(add_help=False); p.add_argument('--frames',type=int,default=60); p.add_argument('--call'); p.add_argument('--dump',action='store_true');p.add_argument('--input',action='append',default=[])
            options=p.parse_args(shlex.split(script.read_text())); inputs=[[] for _ in range(options.frames)]
            for item in options.input:
                frame,event,value=item.split(':',2)
                if int(frame)<len(inputs): inputs[int(frame)].append(dict(type=event,data=json.loads(value)))
            (out/'script.json').write_text(json.dumps(dict(frames=options.frames,call=options.call,inputs=inputs,budget=200000000,fuel=5000000,depth=1024)))
            mods=[re.search(r'^module\s+([\w.]+)',path.read_text(),re.M)[1] for path in [*libs,*files]]
            controls=['--control',case/'control.json'] if (case/'control.json').exists() else []
            for key in ['vm','native']:
                result=invoke([args.target/f'mutation-{key}','compare',out,out/'script.json',out,*controls,*mods],env=dict(os.environ,FAUX_HOST_COUNT=str(len(libs)+1)))
                if result.returncode: row[key]={'code':result.returncode,'error':result.stderr.strip()}
                else:
                    data=json.loads(result.stdout);row[key]={field:data[field] for field in ('attempts','snapshots','fault')}
        return row
    with args.report.open('w') as report, ThreadPoolExecutor(max_workers=args.workers) as workers:
        for row in workers.map(run,sorted(args.corpus.glob('*/*/*/run.txt'))):print(json.dumps(row,ensure_ascii=False),file=report,flush=True)


if __name__=='__main__': main()
