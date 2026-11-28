"""按 compare.py 的实际 JSONL 清单对照两种制品和两条独立回放；不构建任何裁判。

nice -n 19 python3 formal-front/layers.py --report /tmp/layers.jsonl
每行是一个程序；标准输出是汇总。过滤只影响选定范围，不把未覆盖算作一致。
"""
import argparse
from collections import Counter, defaultdict
from decimal import Decimal
from concurrent.futures import ThreadPoolExecutor
from fnmatch import fnmatchcase
from itertools import zip_longest
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
import compare

HERE, ROOT = compare.HERE, compare.ROOT
ABSENT = object()
FAULT = ('kind', 'frame', 'segment', 'semanticSite')
SNAPSHOT = set('frame fault resources entities registries events overlay viewErrors output log tasks mods'.split())
MODULE = re.compile(r'^\s*module\s+([\w]+(?:\s*\.\s*[\w]+)*)\s*:', re.M)
ERRORS = (ValueError, KeyError, TypeError, IndexError, OSError, subprocess.SubprocessError)


def exact_loads(text):
    return json.loads(text, parse_float=Decimal)


def exact_dumps(value):
    if isinstance(value, Decimal):
        text = str(value)
        return text if '.' in text or 'E' in text else text + '.0'
    if isinstance(value, (list, tuple)):
        return '[' + ','.join(map(exact_dumps, value)) + ']'
    if isinstance(value, dict):
        return '{' + ','.join(json.dumps(key) + ':' + exact_dumps(item) for key, item in value.items()) + '}'
    return json.dumps(value, allow_nan=False)


def invoke(args, timeout):
    result = subprocess.run(args, text=True, capture_output=True, timeout=timeout)
    if result.returncode:
        raise ValueError(f'exit {result.returncode}: {(result.stderr or result.stdout).strip()[:2000]}')
    return result


def emit(binary, args, directory, timeout):
    directory.mkdir()
    try:
        invoke([binary, 'emit', *args, '-o', directory], timeout)
    except ERRORS as error:
        return str(error)
    return None


def leaves(left, right, path=()):
    """Compare JSON types strictly. A missing subtree counts each leaf (including empty containers)."""
    present = right if left is ABSENT else left
    compatible = left is ABSENT or right is ABSENT or type(left) is type(right)
    if compatible and isinstance(present, dict):
        keys = sorted(set(() if left is ABSENT else left) | set(() if right is ABSENT else right))
        if keys:
            for key in keys:
                yield from leaves(ABSENT if left is ABSENT else left.get(key, ABSENT),
                                  ABSENT if right is ABSENT else right.get(key, ABSENT), (*path, key))
            return
    if compatible and isinstance(present, list):
        pairs = zip_longest([] if left is ABSENT else left, [] if right is ABSENT else right, fillvalue=ABSENT)
        if (left is not ABSENT and left) or (right is not ABSENT and right):
            for index, pair in enumerate(pairs):
                yield from leaves(*pair, (*path, index))
            return
    status = ('missingRust' if left is ABSENT else 'missingLean' if right is ABSENT else
              'equal' if compatible and left == right else 'different')
    yield path, status


def compare_values(left, right):
    fields = defaultdict(Counter)
    examples = []
    for path, status in leaves(left, right):
        fields[path[0] if path else '$'][status] += 1
        if status != 'equal' and len(examples) < 8:
            examples.append([path, status])
    return dict(fields=dict(fields), examples=examples)


def artifact_pair(name, directories):
    docs, errors = [], {}
    for side, directory in directories.items():
        path = directory / name
        try:
            doc = exact_loads(path.read_bytes()) if path.exists() else ABSENT
            if doc is not ABSENT and not isinstance(doc, dict):
                raise ValueError('制品不是对象')
        except ERRORS as error:
            errors[side] = str(error)
            doc = ABSENT
        docs.append(doc)
    if errors:
        return dict(name=name, status='invalid', errors=errors)
    if all(doc is ABSENT for doc in docs):
        return dict(name=name, status='missingBoth')
    diff = compare_values(*docs)
    status = ('missingRust' if docs[0] is ABSENT else 'missingLean' if docs[1] is ABSENT else
              'different' if diff['examples'] else 'equal')
    return dict(name=name, status=status, **diff)


def snapshot(value):
    if not isinstance(value, dict) or not SNAPSHOT <= value.keys():
        raise ValueError('快照缺少必需字段')

    def identity(record):
        if not isinstance(record, dict) or not set(FAULT) <= record.keys():
            raise ValueError('故障缺少 kind/frame/segment/semanticSite')
        site = record['semanticSite']
        if not isinstance(site, dict) or not {'decl', 'key', 'path', 'operation'} <= site.keys():
            raise ValueError('故障语义位点不完整')
        return {key: record[key] for key in FAULT}

    return dict(value, fault=None if value['fault'] is None else identity(value['fault']),
                viewErrors=[identity(item) for item in value['viewErrors']])


def scenario(folder, frames, work, setup=None):
    parser = argparse.ArgumentParser(add_help=False, exit_on_error=False, allow_abbrev=False)
    parser.add_argument('--frames', type=int, default=60)
    parser.add_argument('--dump', action='store_true')
    parser.add_argument('--call')
    parser.add_argument('--input', action='append', default=[])
    args = shlex.split((folder/'run.txt').read_text()) if folder else ['--frames', str(frames)]
    if setup is not None:
        args.extend(['--call', setup])
    options, extra = parser.parse_known_args(args)
    if extra or options.frames < 0:
        raise ValueError(f'不支持的运行参数：{args}')
    inputs = [[] for _ in range(options.frames)]
    flags = []
    for raw in options.input:
        frame, ty, data = raw.split(':', 2)
        if 0 <= int(frame) < len(inputs):
            inputs[int(frame)].append(dict(type=ty, value=exact_loads(data)))
        flags.extend(['--input', raw])
    config = dict(frames=options.frames, inputs=[], typedInputs=inputs, fuel=5000000, budget=200000000, depth=1024)
    if options.call:
        config['setup'] = options.call
        flags.extend(['--call', options.call])
    controls = json.loads((folder/'control.json').read_text()) if folder and (folder/'control.json').exists() else []
    invalid = work/'invalid.json'
    invalid.write_text('{}')
    config['control'] = [dict(load=dict(artifacts=[str(invalid)])) if op == 'bad-load' else op for op in controls]
    script = work/'script.json'
    script.write_text(exact_dumps(config))
    return options.frames, flags, controls, script


def reference(options, args, folder, frames, flags, controls):
    states = []
    for tick in range(min(frames, 1), frames + 1):
        result = invoke([options.rust, 'run', *args, '--frames', str(tick), '--dump', *flags], options.timeout)
        state = snapshot(exact_loads(result.stdout.rstrip().splitlines()[-1]))
        states.append(state)
        if state['fault'] is not None:
            break
    if controls:
        command = [sys.executable, '-B', __file__, '--session-replay', options.session_lib, folder]
        result = invoke(command, options.timeout)
        replay = list(map(snapshot, exact_loads(result.stdout)))
        if len(replay) != 1 + sum(op != 'bad-load' for op in controls) or compare_values(states[-1], replay[0])['examples']:
            raise ValueError('会话回放的起点或检查点数与 CLI 不一致')
        states.extend(replay[1:])
    return states


def replay(options, script, files, expected, controls, frame_count):
    result = invoke([options.core, script, *files], options.timeout)
    actual = [snapshot(exact_loads(line)) for line in result.stdout.splitlines()]
    rows = []
    operations = [op for op in controls if op != 'bad-load']
    steps = len(expected) - len(operations)
    for index, (left, right) in enumerate(zip_longest(expected, actual, fillvalue=ABSENT)):
        if left is ABSENT or right is ABSENT:
            rows.append(dict(index=index, status='extra' if left is ABSENT else 'missing'))
        else:
            diff = compare_values(left, right)
            rows.append(dict(index=index, frame=left['frame'], faults=int(left['fault'] is not None) + len(left['viewErrors']),
                             status='different' if diff['examples'] else 'equal', **diff))
        rows[-1]['kind'] = ('extra' if index >= len(expected) else 'control:' + operations[index-steps]
                            if index >= steps else 'frame' if frame_count else 'initial')
    bad_load = result.stderr.count('新会话加载失败：') != controls.count('bad-load')
    return dict(status='different' if bad_load or any(row['status'] != 'equal' for row in rows) else 'equal',
                frames=rows, **({'reason': '失败装载次数不同'} if bad_load else {}))


def examine(case, options, work):
    group, label, args, _ = case
    directories = {side: work/side for side in ('rust', 'lean')}
    errors = {side: error for side, directory in directories.items()
              if (error := emit(getattr(options, side), args, directory, options.timeout)) is not None}
    files = [Path(arg) for arg in args if arg != '--mod']
    primary = next((Path(arg) for idx, arg in enumerate(args) if arg != '--mod' and
                    (not idx or args[idx-1] != '--mod') and Path(arg) not in compare.STD), None)
    if primary is not None:
        files.remove(primary)
        files.insert(0, primary)
    names = []
    for file in files:
        match = MODULE.search(file.read_text())
        if not match:
            raise ValueError(f'缺少模块名：{file}')
        names.append(re.sub(r'\s+', '', match[1]) + '.json')
    names = list(dict.fromkeys(names))
    found = {file.name for directory in directories.values() for file in directory.glob('*.json')}
    artifacts = [artifact_pair(name, directories) for name in sorted(found | set(names))]
    unexpected = sorted(found - set(names))
    complete = {side: side not in errors and all((directory/name).is_file() for name in names)
                for side, directory in directories.items()}
    artifact_status = ('incomplete' if errors or any(not flag for flag in complete.values()) else
                       'different' if unexpected or any(item['status'] != 'equal' for item in artifacts) else 'equal')
    behavior = {}
    folder = ROOT/'conformance'/label if group == 'conformance' else None
    try:
        reference_error = None
        if complete['lean'] or (options.rust_replay and complete['rust']):
            frames, flags, controls, script = scenario(folder, options.frames, work, 't.f' if group == 'regression' else None)
            expected = reference(options, args, folder, frames, flags, controls)
    except ERRORS + (argparse.ArgumentError,) as error:
        reference_error = str(error)
    for side in ('lean', 'rust'):
        directory = directories[side]
        if side == 'rust' and not options.rust_replay:
            behavior[side] = dict(status='skipped', reason='未启用可选 Rust 制品回放')
            continue
        missing = [name for name in names if not (directory/name).is_file()]
        if side in errors or missing or reference_error:
            behavior[side] = dict(status='skipped', reason=errors.get(side) or reference_error or f'缺制品：{missing}')
            continue
        try:
            behavior[side] = replay(options, script, [directory/name for name in names], expected, controls, frames)
        except ERRORS as error:
            behavior[side] = dict(status='error', reason=str(error))
    success = (artifact_status == 'equal' and behavior['lean']['status'] == 'equal'
               and (not options.rust_replay or behavior['rust']['status'] == 'equal'))
    return dict(group=group, case=label, status='equal' if success else 'incomplete-or-different',
                artifactStatus=artifact_status, emitErrors=errors, unexpected=unexpected, artifacts=artifacts,
                referenceError=reference_error, behavior=behavior)


def load_manifest(path):
    result = {}
    for line in path.read_text().splitlines():
        row = json.loads(line)
        key = row['group'], row['case']
        if key in result or (row['status'] == 'accept' and (row['rust'], row['lean']) != (0, 0)):
            raise ValueError(f'重复或无效清单项：{key}')
        result[key] = row['status']
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--manifest', type=Path, help='compare.py 完整 JSONL，默认取 comparison.json 的 sourceReport')
    parser.add_argument('--report', type=Path, required=True)
    parser.add_argument('--case', default='*', help='匹配 group/case 的 glob')
    parser.add_argument('--frames', type=int, default=2, help='无 run.txt 的程序的烟测帧数')
    parser.add_argument('--jobs', type=int, choices=(1, 2), default=1, help='并行程序数，每个 worker 串行调用 CLI')
    parser.add_argument('--rust-replay', action='store_true', help='额外回放 Rust 制品；默认只运行 Lean 制品与 Rust 源码')
    parser.add_argument('--timeout', type=int, default=45, help='每个子进程的秒数上限')
    parser.add_argument('--rust', type=Path, default=ROOT/'compiler/target/release/fauxc')
    parser.add_argument('--lean', type=Path, default=HERE/'.lake/build/bin/fauxfront')
    parser.add_argument('--sampler', type=Path, default=compare.TARGET/'debug/front-samples')
    parser.add_argument('--core', type=Path, default=ROOT/'formal/.lake/build/bin/fauxcore')
    parser.add_argument('--session-lib', type=Path, default=ROOT/'compiler/target/release'/('libfaux_web.dylib' if sys.platform == 'darwin' else 'libfaux_web.so'))
    options = parser.parse_args()
    if options.frames < 0 or options.timeout < 1:
        parser.error('frames 须非负，timeout 须为正')
    if os.getpriority(os.PRIO_PROCESS, 0) < 19:
        os.setpriority(os.PRIO_PROCESS, 0, 19)
    manifest = options.manifest or Path(json.loads((HERE/'comparison.json').read_text())['sourceReport'])
    statuses = load_manifest(manifest)
    seeds = max((int(label) + 1 for group, label in statuses if group in ('generated', 'mutated')), default=0)
    totals = defaultdict(Counter)
    artifact_fields = defaultdict(Counter)
    failed = False
    seen = set()
    selected = lambda key: fnmatchcase('/'.join(key), options.case)
    with tempfile.TemporaryDirectory(prefix='front-layers-') as tmp, options.report.open('x') as report, ThreadPoolExecutor(options.jobs) as pool:
        root = Path(tmp)
        for name in ('rust', 'lean', 'core', 'sampler'):
            setattr(options, name, Path(shutil.copy2(getattr(options, name), root/name)))
        def analyze(case):
            key = case[:2]
            status = statuses.get(key, 'not-in-manifest')
            if status != 'accept':
                row = dict(group=key[0], case=key[1], status='skipped', reason=status)
            else:
                try:
                    with tempfile.TemporaryDirectory(dir=root) as work:
                        row = examine(case, options, Path(work))
                except ERRORS as error:
                    row = dict(group=key[0], case=key[1], status='error', reason=str(error))
            return key, status, row

        cases = [case for case in compare.cases(root, seeds, options.sampler) if selected(case[:2])]
        for key, status, row in pool.map(analyze, cases):
            if key in seen:
                raise ValueError(f'重复用例：{key}')
            seen.add(key)
            totals['selection'][status] += 1
            failed |= row['status'] != 'equal' and status != 'reject'
            print(json.dumps(row, ensure_ascii=False), file=report, flush=True)
            totals['programs'][row['status']] += 1
            if 'artifactStatus' in row:
                totals['artifactPrograms'][row['artifactStatus']] += 1
            for item in row.get('artifacts', []):
                totals['artifacts'][item['status']] += 1
                for field, counts in item.get('fields', {}).items():
                    artifact_fields[field].update(counts)
            for side, track in row.get('behavior', {}).items():
                totals[side+'ReplayPrograms'][track['status']] += 1
                for frame in track.get('frames', []):
                    category = 'Frames' if frame['kind'] == 'frame' else 'OtherSnapshots'
                    totals[side+'Replay'+category][frame['status']] += 1
                    totals[side+'PairedFaultRecords']['records'] += frame.get('faults', 0)
        for key in sorted(key for key in statuses.keys() - seen if selected(key)):
            failed = True
            totals['programs']['missing-case'] += 1
            print(json.dumps(dict(group=key[0], case=key[1], status='missing-case', selection=statuses[key])), file=report)
    print(json.dumps(dict(manifest=str(manifest), **totals, artifactFields=artifact_fields), ensure_ascii=False, indent=2))
    return int(failed or not totals['selection']['accept'])


if __name__ == '__main__':
    if sys.argv[1:2] == ['--session-replay']:
        from types import SimpleNamespace
        import session
        session.json = SimpleNamespace(loads=exact_loads, dumps=exact_dumps)
        print(exact_dumps(list(session.replay(sys.argv[2], Path(sys.argv[3])))))
        sys.exit(0)
    sys.exit(main())
