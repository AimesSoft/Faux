import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shlex
import subprocess

NATIVE = Path(__file__).resolve().parent
ROOT = NATIVE.parent
OUTPUT = NATIVE / 'generated/program'


def invoke(*args):
    return subprocess.run(args, capture_output=True, text=True, timeout=20)


def modules(sources):
    return [re.search(r'^module\s+([\w.]+)', path.read_text(), re.M)[1] for path in sources]


def library(source):
    """用到的标准库模块，连同它们自己用到的；与 `faux::library::complete` 相同。"""
    order = re.findall(r'"(\w+)"', (ROOT / 'compiler/src/library.rs').read_text().split('modules! {', 1)[1].split('}', 1)[0])
    wanted, queue = set(), [source.read_text(), 'use std.core']
    while queue:
        for name in re.findall(r'(?:^|[\n;])\s*use\s+std\.(\w+)', queue.pop()):
            if name in order and name not in wanted:
                wanted.add(name)
                queue.append((ROOT / f'std/{name}.fx').read_text())
    return [ROOT / f'std/{name}.fx' for name in order if name in wanted]


def run_case(case, compiler, program, budget):
    try:
        return compare_case(case, compiler, program, budget)
    except subprocess.TimeoutExpired as error:
        return str(case.relative_to(ROOT / 'conformance')), ['超时', str(error.cmd[0])]


def compare_case(case, compiler, program, budget):
    name = case.relative_to(ROOT / 'conformance')
    if list(case.glob('mod_*.fx')):
        return str(name), ['有模组']
    source = case / 'host.fx'
    full = [*library(source), source]
    result = invoke(compiler, *full)
    if result.returncode:
        return str(name), ['前端拒绝', result.stderr.strip()]
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument('--frames', type=int, default=60)
    parser.add_argument('--input', action='append', default=[])
    parser.add_argument('--call')
    parser.add_argument('--dump', action='store_true')
    options = parser.parse_args(shlex.split((case / 'run.txt').read_text()))
    inputs = [[] for _ in range(options.frames)]
    for item in options.input:
        frame, event, value = item.split(':', 2)
        if int(frame) < len(inputs):
            inputs[int(frame)].append(dict(type=event, data=json.loads(value)))
    out = OUTPUT / 'cases' / name
    out.mkdir(parents=True, exist_ok=True)
    sources = full
    emitted = invoke(compiler, 'emit', *sources, '-o', out)
    if emitted.returncode:
        return str(name), ['发射失败', emitted.stderr.strip()]
    script = out / 'script.json'
    script.write_text(json.dumps(dict(frames=options.frames, inputs=inputs, call=options.call,
                                      budget=budget, fuel=5000000, depth=1024)))
    args = [out, script, out, *modules(sources)]
    audit = invoke(program, 'audit', *args)
    yielding = audit.returncode and audit.stderr.strip().startswith('不在封闭验收范围')
    if audit.returncode and not yielding:
        cause = audit.stderr.strip()
        return str(name), ['可达让出' if cause.startswith('不在封闭验收范围') else '管线失败', cause]
    if (case / 'control.json').is_file():
        args[3:3] = ['--control', case / 'control.json']
    result = invoke(program, 'compare', *args)
    if result.returncode:
        cause = result.stderr.strip()
        return str(name), ['未支持' if cause.startswith('未支持') else '失败', cause]
    return str(name), ['让出一致' if yielding else '一致', json.loads(result.stdout)]


def main():
    parser = argparse.ArgumentParser(description='真实制品的原生逐帧差分')
    target = Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/N6-program-target')) / 'release'
    parser.add_argument('--compiler', type=Path, default=target / 'fauxc')
    parser.add_argument('--program', type=Path, default=target / 'program')
    parser.add_argument('--budget', type=int, default=200000000)
    parser.add_argument('--report', type=Path, default=OUTPUT / 'conformance.json')
    args = parser.parse_args()
    cases = sorted(path.parent for path in (ROOT / 'conformance').glob('*/*/run.txt'))
    with ThreadPoolExecutor(max_workers=1) as pool:
        rows = dict(pool.map(lambda case: run_case(case, args.compiler, args.program, args.budget), cases))
    counts = dict(Counter(row[0] for row in rows.values()))
    args.report.write_text(json.dumps(dict(budget=args.budget, counts=counts, cases=rows), ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(counts, ensure_ascii=False))
    return int(any(row[0] in ('发射失败', '管线失败', '未支持', '失败', '超时') for row in rows.values()))


if __name__ == '__main__':
    raise SystemExit(main())
