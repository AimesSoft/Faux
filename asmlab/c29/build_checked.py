import os,subprocess,sys
from pathlib import Path
root=Path(__file__).resolve().parent
target=Path(os.environ['CARGO_TARGET_DIR']).resolve()
(root/'verified.json').unlink(missing_ok=True)
for crate,binary in [('vm','faux-vm'),('oracle','lab-check')]:
    subprocess.run(['cargo','build','-j2','--locked','--offline','--release','--bin',binary],cwd=root/crate,check=True)
subprocess.run([sys.executable,root/'gate.py',target/os.environ.get('CARGO_BUILD_TARGET','')/'release'],check=True)
