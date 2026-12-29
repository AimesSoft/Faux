import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile

NATIVE = Path(__file__).resolve().parent
ROOT = NATIVE.parent
OUTPUT = Path(os.environ.get('FAUX_VERIFY_OUT', Path(tempfile.gettempdir()) / 'faux-native-verify'))
TARGET = Path(os.environ.get('CARGO_TARGET_DIR', NATIVE / 'target')) / os.environ.get('FAUX_VERIFY_PROFILE', 'release')


def modules(sources):
    return [next(line.split()[1].rstrip(';') for line in path.read_text().splitlines()
                 if line.startswith('module ')) for path in sources]


def invoke(*args, timeout=20):
    return subprocess.run(args, capture_output=True, text=True, timeout=timeout)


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
    full = [ROOT / 'std/core.fx', ROOT / 'std/shell.fx', source]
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
    for old in out.glob('*.json'):
        old.unlink()
    sources = full if invoke(compiler, source).returncode else [source]
    emitted = invoke(compiler, 'emit', *sources, '-o', out)
    if emitted.returncode:
        return str(name), ['发射失败', emitted.stderr.strip()]
    # 编译器会自动带上用到的标准库模块，产出了哪些就交给原生端哪些。
    names = sorted(path.stem for path in out.glob('*.json'))
    script = out / 'script.json'
    script.write_text(json.dumps(dict(frames=options.frames, inputs=inputs, call=options.call,
                                      budget=budget, fuel=5000000, depth=1024)))
    args = [out, script, out, *names]
    audit = invoke(program, 'audit', *args)
    yielding = audit.returncode and audit.stderr.strip().startswith('不在封闭验收范围')
    if audit.returncode and not yielding:
        cause = audit.stderr.strip()
        return str(name), ['可达让出' if cause.startswith('不在封闭验收范围') else '管线失败', cause]
    args[3:3] = ['--baseline', out]
    if (case / 'control.json').is_file():
        args[3:3] = ['--control', case / 'control.json']
    # 有的用例故意死循环，要把整份预算跑完两遍才停，时限放宽。
    result = invoke(program, 'compare-shared', *args, timeout=180)
    if result.returncode:
        cause = result.stderr.strip()
        return str(name), ['未支持' if cause.startswith('未支持') else '失败', cause]
    entries = json.loads((out / 'entries.json').read_text())
    if entries['fast_vm'] or entries['exec']:
        return str(name), ['失败', '未修改的程序仍有解释入口', entries]
    return str(name), ['让出一致' if yielding else '一致', json.loads(result.stdout)]


def main():
    parser = argparse.ArgumentParser(description='真实制品的原生逐帧差分')
    target = TARGET
    parser.add_argument('--compiler', type=Path, default=target / 'fauxc')
    parser.add_argument('--program', type=Path, default=target / 'program')
    parser.add_argument('--budget', type=int, default=200000000)
    parser.add_argument('--report', type=Path, default=OUTPUT / 'conformance.json')
    args = parser.parse_args()
    cases = sorted(path.parent for path in (ROOT / 'conformance').glob('*/*/run.txt'))
    with ThreadPoolExecutor(max_workers=4) as pool:
        rows = dict(pool.map(lambda case: run_case(case, args.compiler, args.program, args.budget), cases))
    counts = dict(Counter(row[0] for row in rows.values()))
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(dict(budget=args.budget, counts=counts, cases=rows), ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(counts, ensure_ascii=False))
    return int(any(row[0] in ('发射失败', '管线失败', '未支持', '失败', '超时') for row in rows.values()))


if __name__ == '__main__':
    raise SystemExit(main())
