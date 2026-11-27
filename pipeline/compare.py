"""从仓库根运行 python3 pipeline/compare.py；不在裁判目录生成文件。"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TARGET = Path('/tmp/N4-target')
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / 'conformance'))
from run import equal


def invoke(args):
    return subprocess.run(args, capture_output=True, text=True, timeout=60)


def faults(snapshot):
    def identity(record):
        if record is None:
            return None
        site = record.get('semanticSite')
        kind = record.get('kind')
        if not kind or 'frame' not in record or 'segment' not in record or not isinstance(site, dict) or not {'decl','key','path','operation'} <= site.keys():
            raise ValueError('故障缺种类、帧号、段号或语义位点')
        return [kind, record['frame'], record['segment'], site['decl'], site['key'], site['path'], site['operation']]
    return dict(snapshot, fault=identity(snapshot['fault']), viewErrors=[identity(record) for record in snapshot['viewErrors']])


def compare(case, tmp, lean, compiler):
    pipeline = TARGET / 'debug/faux-pipeline'
    sources = [case / 'host.fx', *sorted(case.glob('mod_*.fx'))]
    local = [sources[0], *(token for mod in sources[1:] for token in ('--mod', mod))]
    full = [ROOT / 'std/core.fx', ROOT / 'std/shell.fx', *local]
    checked = invoke([compiler, *full])
    if checked.returncode:
        return '前端拒绝', checked.stderr.strip().splitlines()[0]
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument('--frames', type=int, default=60)
    parser.add_argument('--input', action='append', default=[])
    parser.add_argument('--call')
    parser.add_argument('--dump', action='store_true')
    options = parser.parse_args(shlex.split((case / 'run.txt').read_text()))
    args = [*(token for item in options.input for token in ('--input', item)), *(['--call', options.call] if options.call else [])]
    run = lambda frames: invoke([compiler, 'run', *full, '--frames', str(frames), '--dump', *args])
    reference = run(options.frames)
    files = local if not invoke([compiler, *local]).returncode else full
    emitted = invoke([compiler, 'emit', *files, '-o', tmp])
    if emitted.returncode:
        return '未支持', '发射：' + emitted.stderr.strip()
    if files == full:
        return '未支持', '标准库依赖：Lean 入口无法区分额外本体模块与模组'
    if options.call or (case / 'control.json').exists():
        return '未支持', '脚本缺开局调用或会话控制'
    inputs = [[] for _ in range(options.frames)]
    for item in options.input:
        frame, _, data = item.split(':', 2)
        if int(frame) < options.frames:
            inputs[int(frame)].append(json.loads(data))
    script = tmp / 'script.json'
    script.write_text(json.dumps(dict(frames=options.frames, inputs=inputs, budget=200000000, fuel=5000000, depth=1024)))
    modules = [re.search(r'^module\s+([\w.]+)', path.read_text(), re.M)[1] for path in sources]
    actual = invoke([pipeline, tmp, script, *modules])
    formal = invoke([lean, script, *(tmp / (mod + '.json') for mod in modules)])
    if reference.returncode:
        return '未支持', '装载故障无逐帧快照：' + reference.stderr.strip()
    if actual.returncode:
        error = actual.stderr.strip()
        status = '未支持' if error.startswith('未支持') else '不一致'
        return status, '管线：' + error
    if formal.returncode:
        return '不一致', 'Lean：' + formal.stderr.strip()
    if not options.frames:
        return '未支持', 'Lean 在零帧不输出初始快照'
    outputs = [[json.loads(line) for line in result.stdout.splitlines()] for result in (formal, actual)]
    observed = []
    for tick in range(1, options.frames + 1):
        result = reference if tick == options.frames else run(tick)
        state = json.loads(result.stdout.splitlines()[-1])
        observed.append(state)
        if state['fault'] is not None:
            break
    if any(len(states) != len(observed) for states in outputs):
        return '不一致', f'快照数量：参考 {len(observed)}，Lean {len(outputs[0])}，管线 {len(outputs[1])}'
    for tick, triple in enumerate(zip(observed, *outputs), 1):
        for name, snapshot in zip(('Lean','管线'), triple[1:]):
            for field in triple[0].keys() | snapshot.keys():
                if field not in triple[0] or field not in snapshot:
                    return '不一致', f'{name} 第 {tick} 帧字段集合不同：{field}'
                if field not in ('fault', 'viewErrors') and not equal(triple[0][field], snapshot[field]):
                    return '不一致', f'{name} 第 {tick} 帧 {field}：{triple[0][field]} ≠ {snapshot[field]}'
            if bool(snapshot['fault']) != bool(triple[0]['fault']) or len(snapshot['viewErrors']) != len(triple[0]['viewErrors']):
                return '不一致', f'{name} 第 {tick} 帧的故障数量或状态不同'
        try:
            expected, formal_state, actual_state = map(faults, triple)
        except ValueError as error:
            return '未支持', str(error)
        if not equal(expected, formal_state) or not equal(expected, actual_state):
            return '不一致', f'第 {tick} 帧故障身份不同'
    return '一致', ''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--lean', type=Path, default=ROOT/'formal/.lake/build/bin/fauxcore')
    parser.add_argument('--report', type=Path)
    parser.add_argument('--compiler', type=Path, default=TARGET/'debug/fauxc')
    parser.add_argument('--no-build', action='store_true')
    args = parser.parse_args()
    for package in (() if args.no_build else ('compiler', 'pipeline')):
        subprocess.run(['cargo', 'build', '--locked', '--manifest-path', ROOT/package/'Cargo.toml', *(['--bin','fauxc'] if package=='compiler' else [])], env=dict(os.environ,CARGO_TARGET_DIR=str(TARGET)),check=True)
    report = {}
    def check(case):
        with tempfile.TemporaryDirectory(prefix='N4-case-') as tmp:
            try:
                result = compare(case.parent, Path(tmp), args.lean, args.compiler)
            except subprocess.TimeoutExpired:
                result = '未支持', '实现运行超时'
        name = str(case.parent.relative_to(ROOT/'conformance'))
        return name,result
    with ThreadPoolExecutor(max_workers=4) as pool:
        for name,result in pool.map(check,sorted((ROOT/'conformance').glob('*/*/expect.txt'))):
            report[name] = result
            print(name, *result, sep='\t', flush=True)
    print(dict(Counter(result[0] for result in report.values())))
    if args.report:
        args.report.write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n')
    return int(any(status in ('未支持','不一致') for status,_ in report.values()))


if __name__ == '__main__':
    sys.exit(main())
