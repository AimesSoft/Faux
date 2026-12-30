"""逐帧对照核心形与语法树解释器；只使用已经编译好的 Lean 程序。"""
import argparse
import fnmatch
import json
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from run import HERE, ROOT, equal, matches, session_command, session_library, standard_files, verify

RUST = '不一致（Rust 的错）'
LEAN = '不一致（Lean 的错或缺口）'
REJECT = '前端按预期拒绝（不计入）'
UNSUPPORTED = 'Lean 未支持'


def uses_function_values(value):
    if isinstance(value, dict):
        return ('makeFn' in value or 'callFn' in value or 'derived' in value
                or isinstance(value.get('fn'), dict) and 'escaping' in value['fn']
                or any(map(uses_function_values, value.values())))
    return isinstance(value, list) and any(map(uses_function_values, value))


def semantic(snapshot):
    def fault(record):
        site = record['semanticSite']
        return {**{key: record[key] for key in ('kind', 'frame', 'segment')},
                'site': {key: site[key] for key in ('decl', 'key', 'path', 'operation')}}
    return {**snapshot, 'fault': fault(snapshot['fault']) if snapshot['fault'] else None,
            'viewErrors': [fault(record) for record in snapshot['viewErrors']]}


def invoke(command, case):
    return subprocess.run(command, cwd=case, capture_output=True, text=True, timeout=60)


def rejected(result, expectation):
    file, line, rule = expectation
    return result.returncode > 0 and any(Path(path).name == file and int(number) == line and matches(rule, message)
        for path, number, message in re.findall(r'^(.+?):(\d+):\d+: (.+)$', result.stderr, re.M))


def extra_cases(root):
    cases = [
        ('woven-return', 'fn f() -> i32 { #exit: return 4 }',
         'patch omit on f at #exit { replace {} }', {'reject': ['host.fox', 3, 'exact-type']}),
        ('nested-stale', 'struct Box { items:[i32] }\nsystem s in p { var s = Box { items:[0] }; alias a = s.items[0]; let t = s; s = t; let n = a }', '',
         {'frame': 0, 'fault': 'missing-place', 'fields': {}}),
        ('stale-before-overlap', 'fn take(a:inout i32,b:inout i32,c:inout i32) {}\nsystem s in p { var xs = [0]; alias a = xs[0]; xs = [0]; let i = 0; take(&xs[0], &xs[i], &a) }', '',
         {'frame': 0, 'fault': 'overlap', 'fields': {}}),
    ]
    for name, body, patch, expect in cases:
        case = root / name
        case.mkdir()
        (case / 'host.fox').write_text('module t : sim\nphase p\n' + body + '\n')
        if patch:
            (case / 'mod_1.fox').write_text('module m : sim\nuse t.*\n' + patch + '\n')
        (case / 'expect.txt').write_text(json.dumps(expect))
        (case / 'run.txt').write_text('--frames 1 --dump')
        yield 'core/' + name, case


def compare(case, out, compiler, lean, session_lib, runner=None):
    mods = sorted(case.glob('mod_*.fox'))
    host = case / 'host.fox'
    local = [host, *(arg for mod in mods for arg in ('--mod', mod))]
    libraries = standard_files(runner)
    full = [*libraries, *local]
    options = argparse.ArgumentParser(add_help=False)
    options.add_argument('--frames', type=int, default=60)
    options.add_argument('--dump', action='store_true')
    options.add_argument('--input', action='append', default=[])
    options.add_argument('--call')
    flags = options.parse_args(shlex.split((case / 'run.txt').read_text()))
    expect = json.loads((case / 'expect.txt').read_text())
    rust = lambda frames: invoke([compiler, 'run', *full, '--frames', str(frames), '--dump',
        *(arg for item in flags.input for arg in ('--input', item)), *(['--call', flags.call] if flags.call else [])], case)
    reference = rust(flags.frames)
    if reference.returncode == 0:
        verify(json.loads(reference.stdout.splitlines()[-1]), expect)
    elif 'reject' in expect:
        if not rejected(reference, expect['reject']):
            return RUST, reference.stderr.strip()
    else:
        return RUST, reference.stderr.strip()
    # 闭合程序无需把无关标准库交给 Lean；它把第一个制品之后的模块全部计入 mods。
    files = local if not runner and 'reject' not in expect and invoke([compiler, *local], case).returncode == 0 else full
    emitted = invoke([compiler, 'emit', *files, '-o', out], case)
    if emitted.returncode:
        if 'reject' in expect and rejected(emitted, expect['reject']):
            return REJECT, '源码已按期望拒绝，没有运行制品'
        if '格式 1 没有补丁启用条件' in emitted.stderr:
            return LEAN, emitted.stderr.strip()
        return RUST, 'Rust 发射：' + emitted.stderr.strip()
    if 'reject' in expect:
        return RUST, 'Rust 裁判拒绝，emit 却成功'
    control_file = case / 'control.json'
    operations = json.loads(control_file.read_text()) if control_file.exists() else []
    invalid = out / 'invalid-session.json'
    if 'bad-load' in operations:
        invalid.write_text('{}')
    control = [dict(load=dict(artifacts=[str(invalid)])) if op == 'bad-load' else op for op in operations]
    typed_inputs = [[] for _ in range(flags.frames)]
    for item in flags.input:
        frame, ty, value = item.split(':', 2)
        if int(frame) < flags.frames:
            typed_inputs[int(frame)].append(dict(type=ty, value=json.loads(value)))
    script = out / 'script.json'
    script.write_text(json.dumps(dict(frames=flags.frames, inputs=[], typedInputs=typed_inputs,
        setup=flags.call, control=control, fuel=5000000, budget=200000000, depth=1024)))
    if files is local:
        libraries = []
    artifacts = [out / (re.search(r'^module\s+([\w.]+)', path.read_text(), re.M)[1] + '.json') for path in [host, *libraries, *mods]]
    if any(uses_function_values(json.loads(artifact.read_text())) for artifact in artifacts):
        return UNSUPPORTED, '尚未实现函数值核心形'
    try:
        execution = invoke([lean, script, *artifacts], case)
    except subprocess.TimeoutExpired:
        return LEAN, 'Lean 在 60 秒内没有返回。见本例 host.fox 与 run.txt'
    if execution.returncode:
        reason = execution.stderr.strip()
        extension_ops = {'openCursor', 'advanceRow', 'conditions', 'snapshot', 'registerValue', 'entryId', 'entryName'}
        if 'Node.op: no inductive constructor matched' in reason:
            for artifact in artifacts:
                if str(artifact) not in reason:
                    continue
                data = json.loads(artifact.read_text())
                for decl in data['decls'] + data['patches']:
                    for node in (decl.get('body') or {}).get('nodes', []):
                        op = node['op']
                        name = next(iter(op)) if isinstance(op, dict) else op
                        if name in extension_ops:
                            return LEAN, f'制品扩展尚无 Lean 解码：{decl["id"]}/{node["key"]} {op}'
        if 'unsupported instruction' in reason:
            return LEAN, reason
        return RUST, '制品校验未过：' + reason
    states = [json.loads(line) for line in execution.stdout.splitlines()]
    bad_loads = sum(line.startswith('新会话加载失败：') for line in execution.stderr.splitlines())
    if bad_loads != operations.count('bad-load'):
        return LEAN, '无效制品的拒绝次数与脚本不符'
    frame_count = 1 if flags.frames == 0 else flags.frames
    if flags.frames == 0:
        expected = semantic(json.loads(reference.stdout.splitlines()[-1]))
        if not states:
            return LEAN, '零帧脚本没有初始快照，无法核对初值'
        try:
            actual = semantic(states[0])
        except KeyError as error:
            return LEAN, f'初始快照缺少契约字段 {error}'
        if not equal(expected, actual):
            return LEAN, f'初始快照不一致：Rust={expected!r}, Lean={actual!r}'
    for tick in range(1, flags.frames + 1):
        expected = semantic(json.loads(rust(tick).stdout.splitlines()[-1]))
        if len(states) < tick:
            return LEAN, f'第 {tick} 帧没有输出'
        try:
            actual = semantic(states[tick - 1])
        except KeyError as error:
            return LEAN, f'第 {tick} 帧的快照缺少契约字段 {error}'
        if not equal(expected, actual):
            keys = [key for key in sorted(set(expected) | set(actual)) if key not in expected or key not in actual or not equal(expected[key], actual[key])]
            reason = f'第 {tick} 帧：' + '; '.join(f'{key}: Rust={expected.get(key)!r}, Lean={actual.get(key)!r}' for key in keys)
            if keys == ['fault'] and expected['fault'] and actual['fault']:
                wanted, got = expected['fault'], actual['fault']
                path = expect['fields'].get('fault.semanticSite.path')
                if path is not None and wanted['site']['path'] == path and wanted == {**got, 'site': {**got['site'], 'path': path}}:
                    return LEAN, '实例化路径与用例指定的具体类型不同。' + reason
            if libraries and 'mods' in keys and actual['mods'] == [*(path.stem for path in artifacts[1:1+len(libraries)]), *expected['mods']]:
                if keys == ['mods']:
                    return LEAN, 'Lean 将本体标准库计入模组。' + reason
                if keys == ['fault', 'mods'] and expected['fault'] and actual['fault']:
                    wanted, got = expected['fault'], actual['fault']
                    message = states[tick - 1]['fault']['message']
                    if got['kind'] == 'Internal' and message.startswith('未提供外部函数：std.'):
                        return LEAN, message + '。' + reason
                    if wanted['site']['operation'] == 2 and got['site']['operation'] == 0 and wanted == {**got, 'site': {**got['site'], 'operation': 2}}:
                        return LEAN, '外部函数在进入后故障，应为施用的操作 2 而非门禁 0。' + reason
            return RUST, reason
        if expected['fault']:
            frame_count = tick
            break
    if len(states) != frame_count + len(operations) - operations.count('bad-load'):
        return LEAN, '帧或会话检查点的输出数量与脚本不符'
    if operations:
        session = invoke(session_command(session_lib, case, runner), case)
        if session.returncode:
            return RUST, session.stderr.strip() or f'会话驱动退出码 {session.returncode}'
        checkpoints = list(map(semantic, json.loads(session.stdout)))
        if len(checkpoints) != len(states) - frame_count + 1:
            return RUST, 'Rust 会话检查点的输出数量与脚本不符'
        try:
            actual = list(map(semantic, states[frame_count - 1:]))
        except KeyError as error:
            return LEAN, f'会话检查点缺少契约字段 {error}'
        if not equal(checkpoints, actual):
            return LEAN, f'会话检查点不一致：Rust={checkpoints!r}, Lean={actual!r}'
    return '一致', ''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--fauxc', type=Path, required=True)
    parser.add_argument('--fauxcore', type=Path, default=ROOT / 'formal/.lake/build/bin/fauxcore')
    parser.add_argument('--session-lib', type=Path, help='Rust 会话库（默认位于 fauxc 同目录）')
    parser.add_argument('--runner', type=Path, help='向编译器和会话驱动显式提供运行器模块')
    parser.add_argument('--case', default='*', help='只重跑分类/用例 glob')
    args = parser.parse_args()
    compiler, lean = (path.resolve(strict=True) for path in (args.fauxc, args.fauxcore))
    if args.runner:
        args.runner = args.runner.resolve(strict=True)
    session_lib = args.session_lib.resolve() if args.session_lib else session_library(compiler)
    groups = {name: [] for name in ('一致', RUST, LEAN, REJECT, UNSUPPORTED)}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        lean = shutil.copy2(lean, root / 'fauxcore')
        cases = [(path.parent.relative_to(HERE).as_posix(), path.parent) for path in sorted(HERE.glob('*/*/expect.txt'))]
        for number, (name, case) in enumerate([*cases, *extra_cases(root)]):
            if not fnmatch.fnmatchcase(name, args.case):
                continue
            try:
                category, reason = compare(case, root / str(number), compiler, lean, session_lib, args.runner)
            except (KeyError, ValueError, OSError, IndexError, subprocess.SubprocessError) as error:
                category, reason = RUST, str(error)
            groups[category].append((name, reason))
    for category, rows in groups.items():
        print(f'{category}：{len(rows)}')
        for name, reason in rows:
            print(' ', name, reason)
    return int(bool(groups[RUST]))


if __name__ == '__main__':
    sys.exit(main())
