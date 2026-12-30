"""从相同的源码参数运行两个前端；未实现、未分类诊断和进程错误都不算一致。"""
import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from functools import partial
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path[:0] = [str(ROOT / 'fuzz'), str(ROOT / 'conformance')]
from campaign import corpus
from run import RULES, matches

TARGET = Path('/tmp/faux-formal-front-target')
STD = [ROOT / 'std' / file for file in ('core.fox', 'shell.fox')]
DIAG = re.compile(r'^(.+?):(\d+):\d+: (.+)$', re.M)


def build(sampler):
    subprocess.run(['lake', 'build'], cwd=HERE, check=True, env={**os.environ, 'LEAN_NUM_THREADS': '1'})
    for manifest, binary in [(ROOT / 'compiler/Cargo.toml', 'fauxc'),
                             (HERE / 'sampler/Cargo.toml', 'front-samples')]:
        if sampler is not None and binary == 'front-samples':
            continue
        subprocess.run(['cargo', 'build', '--locked', '--manifest-path', manifest, '--bin', binary],
                       env={**os.environ, 'CARGO_TARGET_DIR': str(TARGET), 'CARGO_BUILD_JOBS': '1'}, check=True)


def cases(work, seeds, sampler_path=TARGET/'debug/front-samples'):
    findings = ROOT/'fuzz/found/c7c55210ab79e59f3370d7ec3f27cb416b497f5d'
    for label in ('003', '004', '005'):
        folder = findings/label
        mods = [arg for path in sorted(folder.glob('mod_*.fox')) for arg in ('--mod', path)]
        yield 'regression', label, [folder/'host.fox', *mods], None
    loop_patch = HERE/'examples/loop-patch'
    yield 'regression', 'loop-patch', [loop_patch/'host.fox', '--mod', loop_patch/'mod_1.fox'], None
    for contract in sorted((ROOT / 'conformance').glob('*/*/expect.txt')):
        folder = contract.parent
        mods = [arg for path in sorted(folder.glob('mod_*.fox')) for arg in ('--mod', path)]
        yield 'conformance', str(folder.relative_to(contract.parents[2])), [*STD, folder/'host.fox', *mods], json.loads(contract.read_text()).get('reject')
    yield 'std', 'all', sorted((ROOT/'std').glob('*.fox')), None
    stream = [*STD, ROOT/'std/math.fox', ROOT/'std/bits.fox', *sorted((ROOT/'bench/stream/base').glob('*.fox'))]
    yield 'stream', 'base', stream, None
    for mod in sorted((ROOT/'bench/stream/mods').glob('*.fox')):
        yield 'stream', mod.name, [*stream, '--mod', mod], None
    for index, (label, data) in enumerate(corpus()):
        if label.startswith('docs/src/'):
            file = work / f'doc-{index}.fox'
            file.write_bytes(data)
            own = re.search(rb'^module\s+std\.(core|shell)\s*:', data, re.M)
            deps = [path for path in STD if not own or own[1].decode() != path.stem]
            yield 'docs', label, [*deps, file], None
    sampler = subprocess.run([sampler_path, str(seeds)], capture_output=True, check=True)
    lines = sampler.stdout.splitlines()
    if len(lines) != seeds:
        raise ValueError('生成器没有返回全部种子')
    for seed, line in enumerate(lines):
        for kind, files in zip(('generated', 'mutated'), json.loads(line), strict=True):
            folder = work / f'{kind}-{seed}'
            folder.mkdir()
            args = []
            for name, is_mod, text in files:
                file = folder/name
                file.write_text(text)
                args.extend(['--mod', file] if is_mod else [file])
            yield kind, str(seed), args, None


def compare(case, *, rust_path=TARGET/'debug/fauxc', lean_path=HERE/'.lake/build/bin/fauxfront'):
    group, label, args, expected = case
    rust = subprocess.run([rust_path, *args], capture_output=True, text=True, timeout=30)
    lean = subprocess.run([lean_path, 'check', *args], capture_output=True, text=True, timeout=30)
    def diagnostics(proc, lean):
        found = []
        for path, line, msg in DIAG.findall(proc.stderr):
            rules = re.findall(r'^\[([\w-]+)\]', msg) if lean else [rule for rule in RULES if matches(rule, msg)]
            if not lean and re.search(r'这里应当是|语句在这里应当结束', msg): rules.append('syntax')
            if not lean and re.search(r'没有名为 .* 的资源|没有字段|找不到类型', msg): rules.append('scope')
            if not lean and '找不到阶段' in msg: rules.append('missing-order')
            if not lean and '不能让出：' in msg: rules.append('suspend')
            if not lean and ('缺少参数' in msg or msg == '多出来的参数，或者没有这个名字的参数' or
                             re.fullmatch(r'参数 `[^`]+` 给了两次', msg)): rules.append('arity')
            if not lean and '`inputs` 只能用在 `for … in` 的右边' in msg: rules.append('input-source')
            if not lean and re.search(r'注册表 .* 里没有', msg): rules.append('scope')
            if not lean and '不认识的域' in msg: rules.append('domain')
            if not lean and (re.match(r'^找不到 `[^`]+`$', msg) or msg.startswith('找不到可以打补丁的 ')
                             or msg.startswith('找不到要扩展的类型 ')): rules.append('scope')
            if not lean and msg.startswith('这里的量应当是常量：'): rules.append('adjust-constant')
            if not lean and re.match(r'^变体 `[^`]+` 已经存在$', msg): rules.append('duplicate')
            if not lean and msg == '`at expr` 后面应当是 `#名`': rules.append('syntax')
            if not lean and msg.startswith('不认识的声明 '): rules.append('syntax')
            if not lean and msg == '不认识的选择器': rules.append('syntax')
            if not lean and msg == '这不是一个可以调用的东西': rules.append('syntax')
            if not lean and msg == '补丁的 `when` 不能改世界': rules.append('when-effects')
            if not lean and (re.fullmatch(r'`[^`]+` 不能做(算术|这种运算)', msg) or
                             re.fullmatch(r'这类修改只能用在数值上，这里是 `[^`]+`', msg)):
                rules.append('exact-type')
            if not lean and re.match(r'^`[^`]+` 不能当作值来用$', msg): rules.append('not-value')
            if not lean and re.fullmatch(r'`[^`]+` 不是类型', msg): rules.append('not-type')
            found.append((os.path.realpath(path), int(line), frozenset(rules)))
        return found
    left, right = diagnostics(rust, False), diagnostics(lean, True)
    common = {(Path(path).name, line, rule) for path, line, rules in left
              for other, number, labels in right if path == other and line == number
              for rule in rules & labels}
    def covered(source, target):
        return all(any(path == other and line == number and rules & labels
                       for other, number, labels in target) for path, line, rules in source)
    contract = not expected or tuple(expected) in common
    if rust.returncode not in (0, 1) or lean.returncode not in (0, 1, 3): status = 'process-error'
    elif lean.returncode == 3: status = 'unsupported'
    elif rust.returncode != lean.returncode: status = 'disagree'
    elif rust.returncode == 0: status = 'contract-error' if expected else 'accept'
    elif group in ('conformance', 'regression') and expected is None: status = 'contract-error'
    elif common and contract: status = 'reject'
    else: status = 'diagnostic'
    report = dict(group=group, case=label, status=status, rust=rust.returncode, lean=lean.returncode)
    if status == 'reject':
        report['allDiagnosticsCovered'] = covered(left, right) and covered(right, left)
    if status not in ('accept', 'reject') or report.get('allDiagnosticsCovered') is False:
        report.update(rustMessage=rust.stderr, leanMessage=lean.stderr)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--seeds', type=int, default=1024)
    parser.add_argument('--jobs', type=int, choices=(1, 2), default=1)
    parser.add_argument('--report', type=Path, required=True)
    parser.add_argument('--sampler', type=Path, help='已从只读依赖快照构建的生成器')
    options = parser.parse_args()
    build(options.sampler)
    totals = defaultdict(Counter)
    all_covered = 0
    with tempfile.TemporaryDirectory(prefix='faux-front-') as work, options.report.open('w') as report, ThreadPoolExecutor(options.jobs) as pool:
        binaries = [Path(shutil.copy2(path, work)) for path in
                    (TARGET/'debug/fauxc', HERE/'.lake/build/bin/fauxfront', options.sampler or TARGET/'debug/front-samples')]
        compare_snapshot = partial(compare, rust_path=binaries[0], lean_path=binaries[1])
        for row in pool.map(compare_snapshot, cases(Path(work), options.seeds, binaries[2])):
            totals[row['group']][row['status']] += 1
            all_covered += row.get('allDiagnosticsCovered', False)
            print(json.dumps(row, ensure_ascii=False), file=report)
    print(json.dumps(totals, ensure_ascii=False, indent=2))
    print(f'共同拒绝且诊断双向覆盖：{all_covered}')
    return int(any(set(counts) - {'accept','reject'} for counts in totals.values()) or
               all_covered != sum(counts['reject'] for counts in totals.values()))


if __name__ == '__main__':
    sys.exit(main())
