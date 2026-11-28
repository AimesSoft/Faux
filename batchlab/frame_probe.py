"""只在临时快照装计时探针；分母是 step，排除开局、视图和导出快照。"""
import json
import sys
from pathlib import Path

base, evidence=map(Path,sys.argv[1:]); assert base.resolve().is_relative_to(Path('/tmp').resolve())
rows=[row for line in evidence.read_text().splitlines() if (row:=json.loads(line))['batch']]
path=base/'exec/src/reference.rs'; text=path.read_text(); anchor='let step = &region.steps[pc];'
arms=[]
for row in rows:
    name=json.dumps(row['region']); arms.extend([f'({name},{row["start"]}) => TIMER.with(|cell| cell.set(Some(std::time::Instant::now()))),',
        f'({name},{row["end"]+1}) => TIMER.with(|cell| {{ if let Some(start)=cell.take() {{ NANOS.fetch_add(start.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed); }} }}),'])
insert='\nmatch (frame.region.as_str(),pc){'+''.join(arms)+'_=>{}}\n'; assert text.count(anchor)==1
path.write_text(text.replace(anchor,anchor+insert)+'\nthread_local! {static TIMER:std::cell::Cell<Option<std::time::Instant>>=const{std::cell::Cell::new(None)};}\npub static NANOS:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);\n')
path=base/'pipeline/src/lib.rs';text=path.read_text();anchor='match session.step(&self.systems, inputs, fresh_meter())? {';assert text.count(anchor)==1
path.write_text(text.replace(anchor,'''let counter=&faux_exec::reference::NANOS;
                counter.store(0,std::sync::atomic::Ordering::Relaxed);
                let clock=std::time::Instant::now();let measured=session.step(&self.systems,inputs,fresh_meter())?;
                eprintln!("{},{},{}",session.frame,counter.load(std::sync::atomic::Ordering::Relaxed),clock.elapsed().as_nanos());match measured {'''))
