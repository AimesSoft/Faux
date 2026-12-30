"""离线检查 conformance 工程的导入、修改、重建和逐帧执行。"""
import argparse
from collections import Counter
from fnmatch import fnmatchcase
import json
from pathlib import Path
import shlex
import subprocess
import sys

sys.dont_write_bytecode = True
from compare import ROOT, faults
from run import equal, expected_rejection, host_files, verify


def request(case):
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument('--frames', type=int, default=60)
    parser.add_argument('--input', action='append', default=[])
    parser.add_argument('--call')
    parser.add_argument('--dump', action='store_true')
    options = parser.parse_args(shlex.split((case / 'run.txt').read_text()))
    inputs = [[] for _ in range(options.frames)]
    for arg in options.input:
        frame, name, data = arg.split(':', 2)
        if 0 <= int(frame) < options.frames:
            inputs[int(frame)].append(dict(type=name, data=json.loads(data)))
    script = dict(frames=options.frames, call=options.call, inputs=inputs, budget=200_000_000)
    control = case / 'control.json'
    return dict(name=case.relative_to(ROOT / 'conformance').as_posix(),
                hosts=[f.relative_to(ROOT).as_posix() for f in host_files(case)],
                mods=[f.relative_to(ROOT).as_posix() for f in sorted(case.glob('mod_*.fox'))],
                script=script, controls=json.loads(control.read_text()) if control.exists() else [])


def check_frames(pair):
    observed, reference = pair['frames'], pair['reference']
    if len(observed) != len(reference) or not observed:
        raise ValueError(f'快照数不符 {len(observed)} / {len(reference)}')
    for i, (a, b) in enumerate(zip(observed, reference)):
        actual, expected = faults(a), faults(b)
        # 独立重编分配的节点号可能不同，Rust 侧已核对两版索引中相同的文件和字节区间。
        if i in pair['mapped']:
            actual['fault'][4] = expected['fault'][4]
        for name in ('Phases', 'Systems'):
            if name not in expected['registries']:
                actual['registries'].pop(name, None)
        if not equal(actual, expected):
            raise ValueError(f'快照 {i} 不符 {actual} / {expected}')


def check(job, result):
    expect = json.loads((ROOT / 'conformance' / job['name'] / 'expect.txt').read_text())
    if 'error' in result:
        raise ValueError(result['error'])
    if 'reject' in result:
        if not expected_rejection(expect, 1, result['reject']):
            raise ValueError(result['reject'])
        if not expected_rejection(expect, 1, result['pipeline']):
            raise ValueError(f'管线拒绝诊断与预期不符 {result["pipeline"]}')
        return Counter(rejected=1)
    initial, modified = result['initial'], result['modified']
    checkpoints = 1 + sum(op != 'bad-load' for op in job['controls'])
    if len(initial['reference']) < checkpoints:
        raise ValueError('缺控制脚本快照')
    for snapshot in initial['reference'][-checkpoints:]:
        verify(snapshot, expect)
    check_frames(initial)
    check_frames(modified)
    return Counter(rebuilt=1, modified=1, before=len(initial['frames']), after=len(modified['frames']),
                   mapped=len(modified['mapped']))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('pattern', nargs='?', default='*', help='分类/用例 glob')
    pattern = parser.parse_args().pattern
    cases = sorted((ROOT / 'conformance').glob('*/*'))
    jobs = [request(case) for case in cases if case.is_dir() and
            fnmatchcase(case.relative_to(ROOT / 'conformance').as_posix(), pattern)]
    if not jobs:
        parser.error('没有匹配的用例')
    proc = subprocess.run(['cargo', 'run', '--locked', '--offline', '--release', '--manifest-path',
                           'pipeline/Cargo.toml', '--no-default-features', '--features',
                           'faux/embedded-game', '--example', 'check_projects'],
                          cwd=ROOT, text=True, stdout=subprocess.PIPE, check=True,
                          input=''.join(json.dumps(job) + '\n' for job in jobs))
    totals = Counter()
    lines = proc.stdout.splitlines()
    if len(lines) != len(jobs):
        raise ValueError(f'返回了 {len(lines)} / {len(jobs)} 个结果')
    for job, line in zip(jobs, lines):
        row = json.loads(line)
        if job['name'] != row['name']:
            raise ValueError(f'返回了错误的用例名 {row["name"]}')
        try:
            totals.update(check(job, row['result']))
            print('PASS', row['name'], row['result'].get('edit', 'reject'))
        except (IndexError, KeyError, TypeError, ValueError) as error:
            totals['failed'] += 1
            print('FAIL', row['name'], error)
    print(f'{len(jobs)} cases, {totals["rejected"]} rejected, {totals["rebuilt"]} rebuilt, '
          f'{totals["modified"]} modified, {totals["before"]} + {totals["after"]} snapshots, '
          f'{totals["mapped"]} remapped fault sites, {totals["failed"]} failed')
    return int(totals['failed'] > 0)


if __name__ == '__main__':
    sys.exit(main())
