"""按精确十进制的装载或快照差异自动缩小，并保存最终原始输出。"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from lean import load, normalized, reduce_case, same


def archive(binary, core, destination, seed):
    with tempfile.TemporaryDirectory(dir='/tmp') as directory:
        work = Path(directory)
        script = work/'script.json'
        script.write_text('{"frames":3,"inputs":[],"budget":10000000,"fuel":5000000,"depth":1024}')
        original = subprocess.check_output([binary, work, str(seed), str(seed+1)], text=True,
                                           env=dict(os.environ, FAUX_EXTENDED='1')).splitlines()[0]
        (destination/'original.json').write_text(original+'\n')
        def probe(files, save=False):
            name, text = files[0]
            if not text.startswith('module sample') or 'system step' not in text:
                return False
            source = work/name
            source.write_text(text)
            rust = subprocess.run([binary, work, 'replay', source], text=True, capture_output=True,
                                  env=dict(os.environ, FAUX_CHECK_TYPED_VM='1'))
            if rust.returncode:
                return False
            outputs = load(rust.stdout)
            if 'reference' not in outputs:
                return False
            lean = subprocess.run([core, script, work/'sample.json'], text=True, capture_output=True)
            if lean.returncode:
                return False
            frames = normalized([load(line) for line in lean.stdout.splitlines()])
            if seed == 1:
                matches = outputs.get('error') == '数值字面量超出布局'
            else:
                matches = ('pipeline' in outputs and frames[0]['fault'] is None and
                           not same(frames[0]['resources'], outputs['reference'][0]['resources']) and
                           not same(frames[0]['resources'], outputs['pipeline'][0]['resources']))
            if save and matches:
                for filename, data in [('host.fox',text), ('rust.json',rust.stdout), ('lean.jsonl',lean.stdout),
                                       ('sample.json',(work/'sample.json').read_text()), ('script.json',script.read_text())]:
                    (destination/filename).write_text(data)
            return matches
        sources = load(original)['sources']
        assert probe(sources)
        assert probe(reduce_case(sources, probe), True)


if __name__ == '__main__':
    archive(*map(Path, sys.argv[1:4]), int(sys.argv[4]))
