"""从仓库根运行 python3 pipeline/compare.py；不在裁判目录生成文件。"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from functools import partial
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TARGET = Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/N10-target'))
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / 'conformance'))
from run import equal, expected_rejection, host_files, session_command, session_library


def invoke(args, *, timeout):
    return subprocess.run(args, capture_output=True, text=True, timeout=timeout)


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


def uses_new_core(value):
    if isinstance(value, dict):
        return (value.get('kind') in ('interface', 'impl')
                or 'constParam' in value
                or 'makeFn' in value or 'callFn' in value or 'derived' in value
                or isinstance(value.get('fn'), dict) and 'escaping' in value['fn']
                or value.get('op') == 'insertKey'
                or isinstance(value.get('const'), dict) and 'ty' in value['const'] and 'v' in value['const']
                or any(isinstance(param, dict) for param in value.get('generics', []))
                or any(map(uses_new_core, value.values())))
    return isinstance(value, list) and any(map(uses_new_core, value))


def compare(case, tmp, lean, compiler, engine, pipeline=TARGET / 'release/faux-pipeline', *, timeout=240, runner=None):
    run_command = partial(invoke, timeout=timeout)
    sources = [case / 'host.fox', *sorted(case.glob('mod_*.fox'))]
    full = [*host_files(case, runner), *(token for mod in sources[1:] for token in ('--mod', mod))]
    expectation = json.loads((case / 'expect.txt').read_text())
    rule = expectation.get('reject', [None, None, None])[-1]
    checked = run_command([compiler, *full])
    if checked.returncode or 'reject' in expectation:
        if not expected_rejection(expectation, checked.returncode, checked.stderr):
            return '不一致', f'编译结果与预期 {expectation.get("reject")} 不符：{checked.stderr.strip()}'
    recursion_rules = ('polymorphic-recursion', 'polymorphic-projection', 'polymorphic-dispatch')
    load_rule = {'duplicate-impl': '实现冲突', 'polymorphic-recursion': '多态递归的类型实参不同构',
                 'polymorphic-projection': '无法证明实例有限：环上有关联类型投影',
                 'polymorphic-dispatch': '无法证明实例有限：环上派发目标不定',
                 'interface-bound': '不满足接口约束'}.get(rule)
    load_reject = load_rule and any('装载失败：' in line and load_rule in line for line in checked.stderr.splitlines())
    if (rule == 'duplicate-impl' or rule in recursion_rules) and not load_reject:
        return '不一致', '预期装载拒绝，实际没有报告对应装载错误：' + checked.stderr.strip()
    if checked.returncode and not load_reject:
        return '前端拒绝', checked.stderr.strip().splitlines()[0]
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument('--frames', type=int, default=60)
    parser.add_argument('--input', action='append', default=[])
    parser.add_argument('--call')
    parser.add_argument('--dump', action='store_true')
    options = parser.parse_args(shlex.split((case / 'run.txt').read_text()))
    args = [*(token for item in options.input for token in ('--input', item)), *(['--call', options.call] if options.call else [])]
    run = lambda frames: run_command([compiler, 'run', *full, '--frames', str(frames), '--dump', *args])
    reference = run(options.frames)
    emitted = run_command([compiler, 'emit', *full, '-o', tmp])
    if emitted.returncode:
        # 附带临时快照协议等输入时，实例检查已经在写出制品之前进行。
        # 这里没有可交给独立装载器的模块，须与成功发射后的装载拒绝分开计。
        if load_reject:
            for result in (reference, emitted):
                if not (expected_rejection(expectation, result.returncode, result.stderr)
                        and '装载失败：' in result.stderr and load_rule in result.stderr):
                    return '不一致', f'运行或发射缺少预期的实例检查错误：{result.stderr.strip()}'
            return '发射前拒绝', emitted.stderr.strip()
        return '未支持', '发射：' + emitted.stderr.strip()
    if engine == 'Lean' and rule in recursion_rules:
        return 'Lean 未支持', '未接入实例化环检查'
    if engine == 'Lean' and any(uses_new_core(json.loads(path.read_text())) for path in tmp.glob('*.json')):
        return 'Lean 未支持', '制品使用了 Lean 尚未实现的新版核心形'
    controls = case / 'control.json'
    inputs = [[] for _ in range(options.frames)]
    for item in options.input:
        frame, name, data = item.split(':', 2)
        if int(frame) < options.frames:
            value = json.loads(data)
            inputs[int(frame)].append(dict(type=name, **({'data':value} if engine == '管线' else {'value':value})))
    script = tmp / 'script.json'
    config = dict(frames=options.frames, inputs=[], budget=200000000, fuel=5000000, depth=1024)
    config['inputs' if engine == '管线' else 'typedInputs'] = inputs
    if options.call:
        config['call' if engine == '管线' else 'setup'] = options.call
    if engine == 'Lean' and controls.exists():
        invalid = tmp / 'invalid.json'
        invalid.write_text('{}')
        config['control'] = [dict(load=dict(artifacts=[str(invalid)])) if op == 'bad-load' else op for op in json.loads(controls.read_text())]
    script.write_text(json.dumps(config))
    modules = [re.search(r'^module\s+([\w.]+)', path.read_text(), re.M)[1] for path in sources]
    hosts = sorted((path.stem for path in tmp.glob('std.*.json')), key=lambda name: (name != 'std.core', name))
    control_args = ['--control', controls] if controls.exists() else []
    command = ([pipeline, tmp, script, *control_args, *hosts, modules[0], '--mods', *modules[1:]] if engine == '管线'
               else [lean, script, *(tmp / (mod + '.json') for mod in [modules[0], *hosts, *modules[1:]])])
    actual = run_command(command)
    if load_reject:
        if all('装载失败：' in result.stderr and load_rule in result.stderr
               and (expected_rejection(expectation, result.returncode, result.stderr)
                    if engine == '管线' else result.returncode > 0)
               for result in (reference, actual)):
            return '装载拒绝一致', actual.stderr.strip()
        return '不一致', f'{load_rule}：参考={reference.stderr.strip()}；{engine}={actual.stderr.strip()}'
    if reference.returncode:
        return '未支持', '装载故障无逐帧快照：' + reference.stderr.strip()
    if actual.returncode:
        error = actual.stderr.strip()
        status = '未支持' if error.startswith('未支持') else '不一致'
        return status, engine + '：' + error
    if engine == 'Lean' and controls.exists() and 'bad-load' in json.loads(controls.read_text()) and '新会话加载失败：' not in actual.stderr:
        return '不一致', 'Lean 未报告无效制品装载失败'
    states = [json.loads(line) for line in actual.stdout.splitlines()]
    observed = []
    for tick in range(min(1, options.frames), options.frames + 1):
        result = reference if tick == options.frames else run(tick)
        state = json.loads(result.stdout.splitlines()[-1])
        observed.append(state)
        if state['fault'] is not None:
            break
    if controls.exists():
        session_lib = session_library(compiler)
        if not session_lib.is_file():
            return '未支持', '缺 compiler 会话动态库'
        replay = run_command(session_command(session_lib, case, runner))
        if replay.returncode:
            return '未支持', '参考会话回放失败：' + replay.stderr.strip()
        observed.extend(json.loads(replay.stdout)[1:])
    if len(states) != len(observed):
        return '不一致', f'快照数量：参考 {len(observed)}，{engine} {len(states)}'
    for tick, pair in enumerate(zip(observed, states), min(1, options.frames)):
        try:
            expected, snapshot = map(faults, pair)
        except ValueError as error:
            return '未支持', str(error)
        if expected.keys() != snapshot.keys():
            return '不一致', f'第 {tick} 帧字段集合不同'
        if (engine == 'Lean' and expectation.get('fields', {}).get('fault.semanticSite.key') == '$adjust'
                and expected['fault'] is not None and expected['fault'][0] == 'FuelExhausted'
                and expected['fault'][4] == '$adjust' and snapshot['fault'] is None):
            return 'Lean 未支持', '尚未按通知扣合并调整的燃料'
        # 参考解释器不列标准库自己的登记表。
        for name in ('Phases', 'Systems'):
            if name not in expected['registries']:
                snapshot['registries'].pop(name, None)
        for field in expected:
            if not equal(expected[field], snapshot[field]):
                return '不一致', f'第 {tick} 帧 {field}：{expected[field]} ≠ {snapshot[field]}'
    return '一致', ''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--lean', type=Path, default=ROOT/'formal/.lake/build/bin/fauxcore')
    parser.add_argument('--pipeline-only', action='store_true', help='仅对照源码解释器与 Rust 装载管线，不运行 Lean')
    parser.add_argument('--report', type=Path)
    parser.add_argument('--compiler', type=Path, default=TARGET/'release/fauxc')
    parser.add_argument('--pipeline', type=Path, default=TARGET/'release/faux-pipeline')
    parser.add_argument('--runner', type=Path, help='向编译器和会话驱动显式提供运行器模块')
    parser.add_argument('--no-build', action='store_true')
    parser.add_argument('--timeout', type=int, default=240, help='单次子进程运行上限（秒）')
    args = parser.parse_args()
    if args.runner:
        args.runner = args.runner.resolve(strict=True)
    if args.timeout <= 0:
        parser.error('--timeout 必须大于零')
    for package in (() if args.no_build else ('compiler', 'pipeline')):
        subprocess.run(['cargo', 'build', '--release', '-j1', '--locked', '--manifest-path', ROOT/package/'Cargo.toml', *(['--bin','fauxc'] if package=='compiler' else [])], env=dict(os.environ,CARGO_TARGET_DIR=str(TARGET)),check=True)
    if not args.no_build:
        subprocess.run(['cargo', 'build', '--release', '-j1', '--locked', '--manifest-path', ROOT/'compiler/web/Cargo.toml'], env=dict(os.environ,CARGO_TARGET_DIR=str(TARGET)),check=True)
    engines = ('管线',) if args.pipeline_only else ('管线', 'Lean')
    report = {}
    def check(case):
        result = {}
        for engine in engines:
            with tempfile.TemporaryDirectory(prefix='N10-case-') as tmp:
                try:
                    result[engine] = compare(case.parent, Path(tmp), args.lean, args.compiler, engine, args.pipeline, timeout=args.timeout, runner=args.runner)
                except subprocess.TimeoutExpired as error:
                    result[engine] = '未支持', f'{Path(error.cmd[0]).name} 运行超时（{error.timeout} 秒）'
        name = str(case.parent.relative_to(ROOT/'conformance'))
        return name,result
    with ThreadPoolExecutor(max_workers=1) as pool:
        for name,result in pool.map(check,sorted((ROOT/'conformance').glob('*/*/expect.txt'))):
            report[name] = result
            print(name, result, sep='\t', flush=True)
    for engine in engines:
        print(engine, dict(Counter(result[engine][0] for result in report.values())))
    if args.report:
        args.report.write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n')
    return int(any(status in ('未支持','不一致') for result in report.values() for status,_ in result.values()))


if __name__ == '__main__':
    sys.exit(main())
