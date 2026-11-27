"""逐帧对照核心形与语法树解释器；只使用已经编译好的 Lean 程序。"""
import argparse
import json
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from run import HERE, ROOT, equal, matches, verify


def invoke(command, case):
    return subprocess.run(command, cwd=case, capture_output=True, text=True, timeout=60)


def extra_cases(root):
    cases = [
        ('woven-return', 'fn f() -> i32 { #exit: return 4 }',
         'patch omit on f at #exit { replace {} }', {'reject': ['host.fx', 3, 'exact-type']}),
        ('nested-stale', 'struct Box { items:[i32] }\nsystem s in p { var s = Box { items:[0] }; alias a = s.items[0]; let t = s; s = t; let n = a }', '',
         {'frame': 0, 'fault': 'missing-place', 'fields': {}}),
        ('stale-before-overlap', 'fn take(a:inout i32,b:inout i32,c:inout i32) {}\nsystem s in p { var xs = [0]; alias a = xs[0]; xs = [0]; let i = 0; take(&xs[0], &xs[i], &a) }', '',
         {'frame': 0, 'fault': 'missing-place', 'fields': {}}),
    ]
    for name, body, patch, expect in cases:
        case = root / name
        case.mkdir()
        (case / 'host.fx').write_text('module t : sim\nphase p\n' + body + '\n')
        if patch:
            (case / 'mod_1.fx').write_text('module m : sim\nuse t.*\n' + patch + '\n')
        (case / 'expect.txt').write_text(json.dumps(expect))
        (case / 'run.txt').write_text('--frames 1 --dump')
        yield 'core/' + name, case


def compare(case, out, compiler, lean):
    mods = sorted(case.glob('mod_*.fx'))
    host = case / 'host.fx'
    local = [host, *(arg for mod in mods for arg in ('--mod', mod))]
    full = [ROOT / 'std/core.fx', ROOT / 'std/shell.fx', *local]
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
        file, line, rule = expect['reject']
        if not any(Path(path).name == file and int(number) == line and matches(rule, message)
                   for path, number, message in re.findall(r'^(.+?):(\d+):\d+: (.+)$', reference.stderr, re.M)):
            return '不一致', reference.stderr.strip()
    else:
        return '不一致', reference.stderr.strip()
    # 闭合程序无需把无关标准库交给 Lean；它把第一个制品之后的模块全部计入 mods。
    files = local if invoke([compiler, *local], case).returncode == 0 else full
    emitted = invoke([compiler, 'emit', *files, '-o', out], case)
    if emitted.returncode:
        if 'reject' in expect and emitted.stderr.strip() in reference.stderr:
            return 'Lean 一侧尚不支持', '源码已按期望拒绝，没有运行制品'
        if any(reason in emitted.stderr for reason in ('格式 1 不能为无函数体', '格式 1 没有补丁启用条件', '格式 1 的查询只描述必需组件', '格式 1 的 inputs 没有输入类型参数')):
            return 'Lean 一侧尚不支持', emitted.stderr.strip()
        return '不一致', 'Rust 发射：' + emitted.stderr.strip()
    if flags.call or (case / 'control.json').exists():
        return 'Lean 一侧尚不支持', '脚本没有开局调用或会话控制操作'
    if 'reject' in expect:
        return '不一致', 'Rust 裁判拒绝，emit 却成功'
    inputs = [[] for _ in range(flags.frames)]
    for item in flags.input:
        frame, _, value = item.split(':', 2)
        if int(frame) < flags.frames:
            inputs[int(frame)].append(json.loads(value))
    script = out / 'script.json'
    script.write_text(json.dumps(dict(frames=flags.frames, inputs=inputs, fuel=5000000, budget=200000000, depth=1024)))
    artifacts = [out / (re.search(r'^module\s+([\w.]+)', path.read_text(), re.M)[1] + '.json') for path in [host, *mods]]
    execution = invoke([lean, script, *artifacts], case)
    if execution.returncode:
        return '不一致', 'Lean 装载或执行：' + execution.stderr.strip()
    states = [json.loads(line) for line in execution.stdout.splitlines()]
    for tick in range(1, flags.frames + 1):
        expected = json.loads(rust(tick).stdout.splitlines()[-1])
        if len(states) < tick:
            return '不一致', f'第 {tick} 帧没有输出'
        actual = states[tick - 1]
        if not equal(expected, actual):
            keys = sorted(set(expected) | set(actual))
            return '不一致', f'第 {tick} 帧：' + '; '.join(f'{key}: Rust={expected.get(key)!r}, Lean={actual.get(key)!r}' for key in keys if key not in expected or key not in actual or not equal(expected[key], actual[key]))
        if expected['fault']:
            if tick != len(states):
                return '不一致', '故障后仍有输出'
            break
    return '一致', ''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--fauxc', type=Path, required=True)
    parser.add_argument('--fauxcore', type=Path, default=ROOT / 'formal/.lake/build/bin/fauxcore')
    args = parser.parse_args()
    compiler, lean = (path.resolve(strict=True) for path in (args.fauxc, args.fauxcore))
    groups = {name: [] for name in ('一致', '不一致', 'Lean 一侧尚不支持')}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        cases = [(path.parent.relative_to(HERE).as_posix(), path.parent) for path in sorted(HERE.glob('*/*/expect.txt'))]
        for number, (name, case) in enumerate([*cases, *extra_cases(root)]):
            try:
                category, reason = compare(case, root / str(number), compiler, lean)
            except (KeyError, ValueError, OSError, IndexError, subprocess.SubprocessError) as error:
                category, reason = '不一致', str(error)
            groups[category].append((name, reason))
    for category, rows in groups.items():
        print(f'{category}：{len(rows)}')
        for name, reason in rows:
            print(' ', name, reason)
    return int(bool(groups['不一致']))


if __name__ == '__main__':
    sys.exit(main())
