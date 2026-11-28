"""用上一轮冻结的流水线与模块，导出全部区域而非调用轨迹。"""
import json, os, subprocess, tarfile
from pathlib import Path

lab = Path(__file__).resolve().parents[1]
demo = lab/'build/demo'; inputs = demo/'modules'; inputs.mkdir(exist_ok=True)
with tarfile.open(lab/'raw/demo-input.tgz') as archive: archive.extractall(inputs,filter='data')
main = (demo/'pipeline/src/main.rs').read_text()
old = 'loaded.run_control(&script, &controls, |snapshot| println!("{snapshot}"))'
assert main.count(old)==1
source = demo/'pipeline/src/bin/lab-dump.rs';source.parent.mkdir(exist_ok=True)
source.write_text(main.replace(old,'print!("{}", loaded.program); Ok(())'))
meta = json.loads((lab/'raw/demo.json').read_text())
with (demo/'all.exec').open('w') as output:
    subprocess.run(['cargo','run','--offline','--locked','-j1','--release','--bin','lab-dump','--',inputs,demo/'script.json',*meta['hosts'],'--mods',*meta['mods']],cwd=demo/'pipeline',stdout=output,env=dict(os.environ,CARGO_TARGET_DIR='/tmp/asmlab-target'),check=True)
