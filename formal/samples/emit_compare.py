import argparse
from collections import Counter
import json
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

FORMAL = Path(__file__).resolve().parents[1]
SUITE = FORMAL.parent/'conformance'
sys.path.insert(0, str(SUITE))
sys.dont_write_bytecode = True
from run import equal, matches


def semantic(snapshot):
    """按规范比较：故障只取 kind,frame,segment,semanticSite；消息与源码坐标不参与。"""
    def fault(record):
        if record is None:
            return None
        site = record['semanticSite']
        return {'kind': record['kind'], 'frame': record['frame'], 'segment': record['segment'],
                'site': {key: site[key] for key in ('decl', 'key', 'path', 'operation')}}
    return {**snapshot,
            'fault': fault(snapshot['fault']),
            'viewErrors': [fault(record) for record in snapshot['viewErrors']]}


def run(args):
    return subprocess.run(args, capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=300)


def compare(case, directory, options):
    files = [case/'host.fx', *sorted(case.glob('mod_*.fx'))]
    sources = [files[0], *(arg for mod in files[1:] for arg in ['--mod',mod])]
    std = [FORMAL.parent/'std'/name for name in ['core.fx','shell.fx']]
    expected = json.loads((case/'expect.txt').read_text())
    proc = run([options.compiler,'emit', *([] if options.standalone else std), *sources,'-o',directory])
    if proc.returncode:
        if 'reject' in expected:
            name, line, rule = expected['reject']
            if any(Path(path).name == name and int(number) == line and matches(rule,msg)
                   for path,number,msg in re.findall(r'^(.+?):(\d+):\d+: (.+)$',proc.stderr,re.M)):
                return '前端按预期拒绝', ''
        return '未发射', proc.stderr.strip().splitlines()[0]
    if 'reject' in expected: return '未按预期拒绝', str(expected['reject'])
    args = shlex.split((case/'run.txt').read_text()); frames = int(args[args.index('--frames')+1])
    if '--call' in args or '--input' in args or not frames or (case/'control.json').exists():
        return '未对照会话操作', ' '.join(args)
    modules = [re.search(r'^module\s+([\w.]+)', file.read_text(),re.M)[1] for file in files]
    artifacts = [directory/(pkg+'.json') for pkg in modules]
    artifacts[1:1] = sorted(set(directory.glob('*.json')) - set(artifacts))
    script = directory/'frames.json'
    script.write_text(json.dumps(dict(frames=frames,inputs=[],budget=10000000,fuel=5000000,depth=1024)))
    lean = run([FORMAL/'.lake/build/bin/fauxcore',script,*artifacts])
    if lean.returncode: return 'Lean 未装载或执行', lean.stderr.strip()
    snapshots = [json.loads(line) for line in lean.stdout.splitlines()]
    for count in range(1,frames+1):
        rust = run([options.compiler,'run',*std,*sources,'--frames',str(count),'--dump'])
        if rust.returncode: return '参考机未运行', rust.stderr.strip()
        reference = json.loads(rust.stdout.splitlines()[-1])
        if count > len(snapshots) or not equal(semantic(reference),semantic(snapshots[count-1])):
            return '帧不同', f'第 {count} 次推进：Rust={reference} Lean={snapshots[count-1:count]}'
        if reference['fault']: break
    if len(snapshots) != count: return '帧不同', '输出帧数不同'
    return '逐帧一致', ''


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('compiler',type=Path)
    parser.add_argument('--standalone',action='store_true',help='仅发射宿主和模组；参考机仍使用标准库')
    options = parser.parse_args(); options.compiler = options.compiler.resolve(strict=True)
    counts = Counter()
    for case in sorted(path.parent for path in SUITE.glob('*/*/run.txt')):
        with tempfile.TemporaryDirectory() as tmp:
            status, detail = compare(case,Path(tmp),options)
        counts[status] += 1; print(status,case.relative_to(SUITE),detail)
    print(dict(counts))
    sys.exit(bool(set(counts) - {'逐帧一致','前端按预期拒绝'}))
