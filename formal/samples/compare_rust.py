"""Usage: python3 samples/compare_rust.py /tmp/.../debug/fauxc"""
import json
import subprocess
import sys
from pathlib import Path

formal = Path(__file__).resolve().parents[1]
repo = formal.parent
case = repo / 'conformance/patches/adjust-ab'
sample = formal / 'samples/adjust-ab'
compiler = Path(sys.argv[1]).resolve(strict=True)
for frames in (1, 2, 3):
    from tempfile import TemporaryDirectory
    with TemporaryDirectory() as tmp:
        script = Path(tmp)/'frames.json'
        options = json.loads((sample/'script.json').read_text())
        options['frames'] = frames
        script.write_text(json.dumps(options))
        rust = subprocess.check_output([compiler,'run',repo/'std/core.fox',repo/'std/shell.fox',case/'host.fox','--mod',case/'mod_1.fox','--mod',case/'mod_2.fox','--frames',str(frames),'--dump'],text=True)
        lean = subprocess.check_output(['lake','exe','fauxcore',script,sample/'base.json',sample/'mod_a.json',sample/'mod_b.json'],cwd=formal,text=True)
        actual = json.loads(lean.splitlines()[-1]); reference = json.loads(rust.splitlines()[-1])
        if actual != reference: raise AssertionError((frames,actual,reference))
print('adjust-ab: Rust and Lean dumps agree at frames 1, 2, 3')
