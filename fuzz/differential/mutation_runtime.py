"""对全量变异复用同提交的逐帧契约；单例超时单独计数。"""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

root, corpus, target, report = map(Path, sys.argv[1:5])
timeout = int(sys.argv[5]) if len(sys.argv) > 5 else 240
sys.dont_write_bytecode = True
sys.path.insert(0, str(root/'pipeline'))
from compare import compare

with report.open('w') as output:
    for script in sorted(corpus.glob('*/*/*/run.txt')):
        row = {'case': str(script.parent.relative_to(corpus))}
        for engine in ('管线', 'Lean'):
            with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
                try:
                    row[engine] = compare(script.parent, Path(tmp), root/'formal/.lake/build/bin/fauxcore',
                                          target/'fauxc', engine, target/'faux-pipeline', timeout=timeout)
                except subprocess.TimeoutExpired as error:
                    row[engine] = ['超时', Path(error.cmd[0]).name]
        print(json.dumps(row, ensure_ascii=False), file=output, flush=True)
