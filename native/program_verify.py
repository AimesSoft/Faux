import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

NATIVE = Path(__file__).resolve().parent
ROOT = NATIVE.parent
OUTPUT = Path(os.environ.get('FAUX_VERIFY_OUT', Path(tempfile.gettempdir()) / 'faux-native-verify'))
TARGET = Path(os.environ.get('CARGO_TARGET_DIR', NATIVE / 'target')) / os.environ.get('FAUX_VERIFY_PROFILE', 'release')


sys.path.insert(0, str(ROOT))
from conformance.run import equal, expected_rejection, field, host_files, verify
from pipeline.compare import faults


def modules(sources):
    return [next(line.split()[1].rstrip(';') for line in path.read_text().splitlines()
                 if line.startswith('module ')) for path in sources]


def invoke(*args, timeout=20):
    return subprocess.run(args, capture_output=True, text=True, timeout=timeout)


def run_case(case, compiler, program, budget, delivery=False, runner=None):
    try:
        return compare_case(case, compiler, program, budget, delivery, runner)
    except subprocess.TimeoutExpired as error:
        return str(case.relative_to(ROOT / 'conformance')), ['超时', str(error.cmd[0])]


def check_dispatch(row, modes):
    """Check the frozen partition and observed edges independently of the source budget."""
    if not row['version'] or not row[modes[0]]['execution'] or len({row[key]['execution'] for key in modes}) != 1:
        raise ValueError('执行身份不一致')
    # 即使源码运行器使用不同预算，也要直接对照同预算的各套交付结果。
    # JSON 的 true 和 1 在 Python 中相等，按编码比较才能发现值类型的变化。
    baseline = modes[0]
    reference = row[baseline]['outcome']
    required = {'attempts', 'committed', 'fault', 'snapshot', 'timed_frames'}
    if missing := required - reference.keys():
        raise ValueError(f'{baseline} 缺少执行结果 {sorted(missing)}')
    for key in modes[1:]:
        actual = row[key]['outcome']
        for name in sorted((actual.keys() | reference.keys()) - {'native_frame_ns', 'oracle_frame_ns'}):
            if (name not in actual or name not in reference
                    or json.dumps(actual[name], sort_keys=True) != json.dumps(reference[name], sort_keys=True)):
                raise ValueError(f'{key} 与 {baseline} 的执行结果 {name} 不同')
    vm, jit = row['interpreter'], row['jit']
    if sorted(vm['bytecode']) != sorted(jit['jit']) or vm['aot'] != jit['aot']:
        raise ValueError('两种增量策略选择了不同的入口集合')
    if vm['jit'] or jit['bytecode']:
        raise ValueError('增量入口不属于所选策略')
    full = row.get('native', vm)
    if full['bytecode'] or full['jit'] or full['aot'] != vm['aot'] + len(vm['bytecode']):
        raise ValueError('全量原生与增量的入口覆盖不同')
    if not row['counted']:
        return
    calls_by_site = {}
    for key in modes:
        plan = row[key]
        stats = plan['counts']
        directions = Counter()
        calls_by_site[key] = Counter()
        for bridge in stats.get('bridges', []):
            edge = bridge['key']
            site = edge.get('site') or {}
            if (not site.get('node') or not isinstance(site.get('ordinal'), int)
                    or site['ordinal'] < 0 or not edge.get('target') or bridge['calls'] <= 0):
                raise ValueError(f'{key} 跨界位置缺失或次数无效')
            directions[edge['direction']] += bridge['calls']
            # 内联可改变物理调用者，按原语义位置和实际目标对照。
            forward = edge['direction'] in ('aot_to_jit', 'native_to_vm')
            identity = forward, site['node'], site['ordinal'], edge['target']
            calls_by_site[key][identity] += bridge['calls']
        expected = Counter({name: stats[name] for name in
                            ('native_to_vm', 'vm_to_native', 'aot_to_jit', 'jit_to_aot')})
        if directions != expected:
            raise ValueError(f'{key} 调用位置与跨界总数不同 {directions} {expected}')
        if any(n <= 0 for n in stats['regions'].values()) or sum(stats['regions'].values()) != stats['ops']:
            raise ValueError(f'{key} 各区域指令数与总数不符')
        missing = stats['regions'].keys() - plan['bytecode'].keys()
        if missing:
            raise ValueError(f'{key} 计划外解释执行 {sorted(missing)}')
        missing = stats['jit_regions'].keys() - set(plan['jit'])
        if missing:
            raise ValueError(f'{key} 计划外 JIT 执行 {sorted(missing)}')
        visits = stats['jit_regions'].values()
        if any(min(v['calls'], v['resumes']) < 0 or not (v['calls'] or v['resumes']) for v in visits):
            raise ValueError(f'{key} JIT 区域缺少实际进入或恢复记录')
        calls = sum(item['calls'] for item in visits)
        if calls < stats['aot_to_jit']:
            raise ValueError(f'{key} JIT 进入次数少于跨界调用次数')
        if not plan['bytecode'] and (stats['native_to_vm'] or stats['vm_to_native']):
            raise ValueError(f'{key} 无解释入口却跨入或调出解释器')
        if not plan['jit'] and (stats['aot_to_jit'] or stats['jit_to_aot']):
            raise ValueError(f'{key} 无即时编译入口却跨入或调出 JIT')
    left, right = vm['counts'], jit['counts']
    if bool(left['ops']) != bool(right['jit_regions']):
        raise ValueError('两种策略中只有一种执行了增量')
    if (left['native_to_vm'], left['vm_to_native']) != (right['aot_to_jit'], right['jit_to_aot']):
        raise ValueError('两种增量的实际双向跨界次数不同')
    interpreted, generated = calls_by_site['interpreter'], calls_by_site['jit']
    if interpreted != generated:
        raise ValueError(f'跨界调用位置或目标不同 {interpreted - generated} {generated - interpreted}')


def delivery_coverage(rows):
    """Count cases, including changes that needed no new code or only touched cold paths."""
    passed = [row for kind, row in rows.values() if kind in ('增量一致', '全原生一致')]
    counted = [row['interpreter']['counts'] for row in passed if row['counted'] is True]
    return dict(compared=len(passed), counted=len(counted),
                prepared=sum(bool(row['interpreter']['bytecode']) for row in passed),
                entered=sum(bool(s['ops']) for s in counted),
                forward=sum(bool(s['native_to_vm']) for s in counted),
                reverse=sum(bool(s['vm_to_native']) for s in counted),
                either=sum(bool(s['native_to_vm'] or s['vm_to_native']) for s in counted))


def check_delivery(row, modes, source, expect):
    """Compare delivery with the source interpreter, including semantic fault identity."""
    verify(source, expect)
    expected = faults(source)
    for key in modes:
        snapshot = row[key]['outcome']['snapshot']
        # 逐字段检查还包括用例指明的来源行号，跨后端比较按语义位点。
        for path, value in expect['fields'].items():
            if not equal(field(snapshot, path), value):
                raise ValueError(f'{key} {path} 期望 {value!r}，得到 {field(snapshot, path)!r}')
        actual = faults(snapshot)
        if actual.keys() != expected.keys():
            raise ValueError(f'{key} 快照字段集合不同')
        for name, value in expected.items():
            if not equal(actual[name], value):
                raise ValueError(f'{key} {name} 与源码执行不同，{actual[name]!r} ≠ {value!r}')


def compare_case(case, compiler, program, budget, delivery=False, runner=None):
    name = case.relative_to(ROOT / 'conformance')
    mods = sorted(case.glob('mod_*.fox'))
    if mods and not delivery:
        return str(name), ['有模组']
    source = case / 'host.fox'
    full = host_files(case, runner)
    result = invoke(compiler, *full, *(arg for mod in mods for arg in ('--mod', mod)))
    expect = json.loads((case / 'expect.txt').read_text())
    if result.returncode:
        if delivery and not expected_rejection(expect, result.returncode, result.stderr):
            return str(name), ['失败', '意外的前端拒绝', result.stderr.strip()]
        return str(name), ['前端拒绝', result.stderr.strip()]
    if delivery and 'reject' in expect:
        return str(name), ['失败', '前端没有拒绝', expect['reject']]
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument('--frames', type=int, default=60)
    parser.add_argument('--input', action='append', default=[])
    parser.add_argument('--call')
    parser.add_argument('--dump', action='store_true')
    arguments = shlex.split((case / 'run.txt').read_text())
    options = parser.parse_args(arguments)
    inputs = [[] for _ in range(options.frames)]
    for item in options.input:
        frame, event, value = item.split(':', 2)
        if int(frame) < len(inputs):
            inputs[int(frame)].append(dict(type=event, data=json.loads(value)))
    out = OUTPUT / ('delivery' if delivery else 'cases') / name
    out.mkdir(parents=True, exist_ok=True)
    if not delivery:
        for old in out.glob('*.json'):
            old.unlink()
    script = out / 'script.json'
    config = dict(frames=options.frames, inputs=inputs, call=options.call,
                  budget=budget, fuel=5000000, depth=1024)
    if delivery:
        script.write_text(json.dumps(config))
        files = [*full[:-1], source.name]
        # 部分根模块在获得接口实现前无法单独构成合法程序。
        # 用独立前端找出首个合法前缀。交付器构建或选版失败时不能重选前缀。
        required = 0
        while required < len(mods):
            prefix = invoke(compiler, *full, *(arg for mod in mods[:required] for arg in ('--mod', mod)))
            if prefix.returncode == 0:
                break
            if prefix.returncode < 0:
                return str(name), ['失败', '检查基础版本时前端异常退出']
            required += 1
        if required:
            files.extend(['--required', *(path.name for path in mods[:required])])
        if required < len(mods):
            files.extend(['--mods', *(path.name for path in mods[required:])])
        controls = case / 'control.json'
        flags = ['--control', controls] if controls.exists() else []
        result = invoke(program, 'compare-delivery', case, script, out, *flags, *files, timeout=1200)
        if result.returncode:
            return str(name), ['失败', result.stderr.strip() or f'退出码 {result.returncode}']
        row = json.loads(result.stdout)
        row['required'] = [path.name for path in mods[:required]]
        incremental = required < len(mods)
        modes = ['interpreter', 'jit'] + (['native'] if incremental else [])
        try:
            check_dispatch(row, modes)
        except (ValueError, KeyError, TypeError) as error:
            return str(name), ['失败', str(error), row]
        for key in modes:
            actual = row[key]['outcome']
            if actual['committed'] != expect['frame'] or bool(actual['fault']) != ('fault' in expect):
                return str(name), ['失败', '提交帧或故障与预期不符', row]
        # 源码命令行固定使用 200M 预算。其他预算仍与同一预算的执行形参考逐帧比较。
        row['sourceComparison'] = budget == 200000000
        if row['sourceComparison']:
            # 初版之后引入的库属于扩展。完整保留发布物的包序和归属，包括源码的计量规则。
            sources = []
            for index, path in enumerate(row['files']):
                if index >= row['hosts']:
                    sources.append('--mod')
                sources.append((ROOT if path.startswith('std/') else case) / path)
            source_run = invoke(compiler, 'run', *sources,
                                *arguments, *([] if options.dump else ['--dump']),
                                *([] if '--frames' in arguments else ['--frames', str(options.frames)]),
                                timeout=1200)
            if source_run.returncode:
                return str(name), ['失败', '源码执行失败', source_run.stderr.strip()]
            try:
                check_delivery(row, modes, json.loads(source_run.stdout.splitlines()[-1]), expect)
            except (IndexError, ValueError, KeyError, TypeError) as error:
                return str(name), ['失败', str(error), row]
        return str(name), ['增量一致' if incremental else '全原生一致', row]
    sources = full if runner or invoke(compiler, source).returncode else [source]
    emitted = invoke(compiler, 'emit', *sources, '-o', out)
    if emitted.returncode:
        return str(name), ['发射失败', emitted.stderr.strip()]
    # 编译器会自动带上用到的标准库模块，产出了哪些就交给原生端哪些。
    names = sorted(path.stem for path in out.glob('*.json'))
    script.write_text(json.dumps(config))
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
    result = invoke(program, 'compare-shared', *args, timeout=1200)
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
    parser.add_argument('--runner', type=Path, help='向编译器和交付器显式提供运行器模块')
    parser.add_argument('--delivery', action='store_true', help='从完整发布物逐帧对照两种交付配置，包含扩展包')
    parser.add_argument('--require-counts', action='store_true', help='要求每个可执行的交付用例都启用实际执行计数')
    parser.add_argument('--budget', type=int, default=200000000)
    parser.add_argument('--report', type=Path, default=None)
    args = parser.parse_args()
    if args.require_counts and not args.delivery:
        parser.error('--require-counts 需与 --delivery 一起使用')
    if args.runner:
        args.runner = args.runner.resolve(strict=True)
    if args.report is None:
        args.report = OUTPUT / ('delivery.json' if args.delivery else 'conformance.json')
    cases = sorted(path.parent for path in (ROOT / 'conformance').glob('*/*/run.txt'))
    with ThreadPoolExecutor(max_workers=4) as pool:
        rows = dict(pool.map(lambda case: run_case(case, args.compiler, args.program, args.budget, args.delivery, args.runner), cases))
    counts = dict(Counter(row[0] for row in rows.values()))
    args.report.parent.mkdir(parents=True, exist_ok=True)
    report = dict(budget=args.budget, counts=counts, cases=rows)
    if args.delivery:
        report['coverage'] = delivery_coverage(rows)
    args.report.write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(counts, ensure_ascii=False))
    if args.require_counts:
        coverage = report['coverage']
        print(json.dumps(coverage))
        if not coverage['compared']:
            print('没有成功执行的交付用例', file=sys.stderr)
            return 1
        if coverage['counted'] != coverage['compared']:
            print('交付计数缺失，请用 --features faux-vm/count 构建 program', file=sys.stderr)
            return 1
    return int(any(row[0] in ('发射失败', '管线失败', '未支持', '失败', '超时') for row in rows.values()))


if __name__ == '__main__':
    raise SystemExit(main())
