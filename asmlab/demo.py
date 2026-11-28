"""在独立副本给参考执行器加轨迹探针；不修改流水线或执行器源文件。"""
from pathlib import Path
import hashlib, shutil, json, os, subprocess, sys
from collections import Counter

lab = Path(__file__).resolve().parent
dest = lab/'build/demo'
art = Path(sys.argv[1]).resolve()
for crate in ('compiler','exec','pipeline'):
    src = lab.parent/crate
    for path in [src/'Cargo.toml', src/'Cargo.lock', *(src/'src').rglob('*.rs')]:
        if path.exists():
            out = dest/crate/path.relative_to(src)
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path,out)
path = dest/'exec/src/reference.rs'
text = path.read_text()
anchor = 'let step = &region.steps[pc];'
assert text.count(anchor)==1
path.write_text(text.replace(anchor,anchor+'''
            {
                use std::io::Write;
                thread_local! { static FILE: std::cell::RefCell<std::io::BufWriter<std::fs::File>> = std::cell::RefCell::new(std::io::BufWriter::new(std::fs::File::create(std::env::var("ASM_TRACE").unwrap()).unwrap())); }
                let name = serde_json::to_value(&step.op).unwrap();
                let op = name.as_str().or_else(||name.as_object().and_then(|m|m.keys().next().map(String::as_str))).unwrap();
                FILE.with_borrow_mut(|file| writeln!(file,"{}\\t{}\\t{}\\t{}\\t{}",state.frame,self.segment,frame.region,pc,op).unwrap());
            }'''))
env = dict(os.environ, CARGO_TARGET_DIR='/tmp/asmlab-target', ASM_TRACE=str(dest/'trace'))
subprocess.run(['cargo','build','--release','--locked','--offline'], cwd=dest/'pipeline',env=env,check=True)
mods = ['symbiosis','deepcurrent']
hosts = ['std.core','std.shell','std.tide', *sorted(p.stem for p in art.glob('tidegarden.*.json'))]
script = dest/'script.json'; script.write_text(json.dumps(dict(frames=60,call='tidegarden.setup.new_game')))
with (dest/'frames').open('w') as out:
    subprocess.run(['/tmp/asmlab-target/release/faux-pipeline',art,script,*hosts,'--mods',*mods],stdout=out,check=True,env=env)
grams = Counter(); runs=[]; last=None; run=[]
for line in (dest/'trace').open():
    frame,segment,region,pc,op=line.rstrip().split('\t'); pc=int(pc)
    if last!=(frame,segment,region,pc):
        if run: runs.append(run)
        run=[]
    run.append(op); last=(frame,segment,region,pc+1)
    for width in (2,3):
        if len(run)>=width: grams[tuple(run[-width:])]+=1
if run:runs.append(run)
rank=grams.most_common(); curve={}; total=sum(map(len,runs))
for top in (1,2,4,8,16,32,64):
    chosen=set(dict(rank[:top])); covered=saved=0
    for run in runs:
        index=0
        while index<len(run):
            width=next((n for n in (3,2) if index+n<=len(run) and tuple(run[index:index+n]) in chosen),1)
            if width>1: covered+=width; saved+=width-1
            index+=width
    curve[top]=[covered/total,saved/total]
(lab/'raw/demo.json').write_text(json.dumps(dict(hosts=hosts,mods=mods,script=json.loads(script.read_text()),frames=sum(1 for _ in (dest/'frames').open()),ops=total,frequencies=rank,curve=curve,trace_sha256=hashlib.sha256((dest/'trace').read_bytes()).hexdigest()),indent=2))
