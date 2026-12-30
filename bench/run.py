"""运行八类负载；只把帧内时间记入表格。"""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import random
import statistics
import subprocess

ROOT = Path(__file__).resolve().parent
TARGET = Path('/tmp/faux-tier2-bench-target')
CLI = TARGET / 'release/fauxc'
LUA = '/opt/homebrew/bin/luajit'
CASES = ('math', 'calls', 'fields', 'array', 'map', 'query', 'tasks', 'patch0', 'patch1', 'patch3')
ENGINES = ('Rust', 'Faux', 'LuaJIT 开', 'LuaJIT 关', 'Node')


def build():
    source = ROOT.parent / 'compiler'
    shadow = TARGET / 'snapshot'
    files = [Path('Cargo.toml'), Path('Cargo.lock'), Path('web/Cargo.toml'), Path('web/src/lib.rs')]
    files += sorted(path.relative_to(source) for path in (source / 'src').rglob('*.rs'))
    digest = hashlib.sha256()
    for path in files:
        data = (source / path).read_bytes()
        digest.update(str(path).encode() + b'\0' + data + b'\0')
        if str(path) == 'src/main.rs':
            text = data.decode()
            for anchor, probe in [
                ('    for _ in 0..frames {', '    unsafe { bench_begin(); }\n    let clock = std::time::Instant::now();'),
                ('    println!("运行到第', '    let elapsed = clock.elapsed();\n    unsafe { bench_end(); }\n    println!("BENCH_NS {}", elapsed.as_nanos());'),
            ]:
                if text.count(anchor) != 1:
                    raise RuntimeError('计时边界已改变，请核对命令行入口')
                text = text.replace(anchor, probe + '\n' + anchor)
            data = (text + '\nunsafe extern "C" { fn bench_begin(); fn bench_end(); }\n').encode()
        dest = shadow / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        if not dest.exists() or dest.read_bytes() != data:
            dest.write_bytes(data)
    sampler_hash = hashlib.sha256((ROOT / 'sampler.c').read_bytes()).hexdigest()[:12]
    obj = TARGET / f'sampler-{sampler_hash}.o'
    subprocess.run(['cc', '-O2', '-c', ROOT / 'sampler.c', '-o', obj], check=True)
    env = dict(os.environ, CARGO_TARGET_DIR=str(TARGET), CARGO_PROFILE_RELEASE_DEBUG='1')
    subprocess.run(['cargo', 'rustc', '--manifest-path', shadow / 'Cargo.toml', '--locked', '--release',
                    '--bin', 'fauxc', '--', '-C', f'link-arg={obj}'], env=env, check=True)
    subprocess.run(['rustc', '-O', ROOT / 'native.rs', '-o', TARGET / 'native'], check=True)
    return digest.hexdigest()


def measure(engine, case, count, log=None):
    if engine == 'Faux':
        depth = int(case[-1]) if case.startswith('patch') else 0
        kernel = 'patch' if case.startswith('patch') else case
        frames = count * (2 if case == 'tasks' else 1)
        args = [CLI, 'run', '--frames', str(frames), '--dump', 'faux/common.fox', f'faux/{kernel}.fox']
        for layer in ('first', 'second', 'third')[:depth]:
            args.extend(['--mod', f'faux/{layer}.fox'])
        env = os.environ.copy()
        env.pop('FAUX_PC_LOG', None)
        if log:
            env['FAUX_PC_LOG'] = str(log)
        lines = subprocess.check_output(args, cwd=ROOT, env=env, text=True).splitlines()
        state = json.loads(lines[-1]); out = state['resources']['out']
        if (state['frame'], state['fault'], out['turn'], state['tasks'], len(state['mods'])) != (frames, None, count, 0, depth):
            raise ValueError(f'{case} 未正常完成：{state}')
        return int(next(line.split()[1] for line in lines if line.startswith('BENCH_NS '))), out['total']
    command = {'Rust': [TARGET / 'native'], 'LuaJIT 开': [LUA, 'ref.lua'],
               'LuaJIT 关': [LUA, '-joff', 'ref.lua'], 'Node': ['node', 'ref.js']}[engine]
    elapsed, value = subprocess.check_output([*command, case, str(count)], cwd=ROOT, text=True).split()
    return int(elapsed), int(value)


def extend_short_batch(run, checked):
    median = statistics.median(run['ns'])
    if median >= 10_000_000:
        return
    run['short_batch'] = dict(run)
    run['count'] = 17 * math.ceil(60_000_000 * run['count'] / (median * 17))
    run['ns'] = [checked(run['count']) for _ in range(5)]


def paired_patches(report):
    order = ['patch0', 'patch1', 'patch3']
    rng = random.Random(303)
    count = 510
    samples = []
    for _ in range(9):
        rng.shuffle(order)
        row = {}
        for case in order:
            elapsed, value = measure('Faux', case, count)
            if value != (count // 17 * report['checks']['calls'][-1]) % 1000003:
                raise ValueError('补丁链的校验值不一致')
            row[case] = elapsed
        samples.append(row)
    report['paired_patches'] = {'count': count, 'ns': samples}
    for case in ('patch1', 'patch3'):
        deltas = [(row[case] - row['patch0']) / (512 * count) for row in samples]
        ratios = [row[case] / row['patch0'] for row in samples]
        print(f'{case}：相对直调 {statistics.median(ratios):.2f}×，每次热调用多 {statistics.median(deltas):.1f} ns')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--profile', action='store_true', help='另外采集每项的解释器指令地址')
    options = parser.parse_args()
    digest = build()
    report = {'compiler_sha256': digest, 'samples': {}, 'checks': {}}
    rng = random.Random(302)
    for case in CASES:
        prefix = [measure('Rust', case, count)[1] for count in range(1, 18)]
        report['checks'][case] = prefix
        def checked(engine, count, log=None):
            elapsed, value = measure(engine, case, count, log)
            cycles, tail = divmod(count, 17)
            expected = (cycles * prefix[-1] + (prefix[tail-1] if tail else 0)) % 1000003
            if value != expected:
                raise ValueError(f'{case} {engine} {count} 单元：{value} ≠ {expected}')
            return elapsed
        if case.startswith('patch') and prefix != report['checks']['calls']:
            raise ValueError('补丁改变了热函数结果')
        runs = {}
        for engine in ENGINES:
            for count in range(1, 18):
                checked(engine, count)
            count = 17 if engine == 'Faux' else 1700
            trial = checked(engine, count)
            runs[engine] = {'count': 17 * max(1, math.ceil(60_000_000 * count / (trial * 17))), 'ns': []}
        for repeat in range(5):
            order = list(ENGINES); rng.shuffle(order)
            for engine in order:
                run = runs[engine]
                run['ns'].append(checked(engine, run['count']))
        for engine, run in runs.items():
            extend_short_batch(run, lambda count: checked(engine, count))
        report['samples'][case] = runs
        if options.profile:
            run = runs['Faux']; log = TARGET / f'{case}.pcs'
            checked('Faux', math.ceil(1.8e9 * run['count'] / statistics.median(run['ns'])), log)
        print(f'{case} 已校验并计时', flush=True)
    paired_patches(report)
    (ROOT / 'results.json').write_text(json.dumps(report, indent=2) + '\n')
    print('| 负载 | ' + ' | '.join(ENGINES) + ' |\n|---|' + '---:|' * len(ENGINES))
    for case, runs in report['samples'].items():
        times = [statistics.median(runs[name]['ns']) / runs[name]['count'] / 1000 for name in ENGINES]
        print('| ' + case + ' | ' + ' | '.join(f'{value:.3f} ({value/times[0]:.1f}×)' for value in times) + ' |')
    if options.profile:
        from profile_vm import summarize
        summarize(CLI, CASES, TARGET, ROOT)


if __name__ == '__main__':
    main()
