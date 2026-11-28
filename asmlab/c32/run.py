"""逐进程交错测量；所有样本与基线快照核对。"""
import argparse
from collections import defaultdict
from contextlib import nullcontext
import hashlib
import json
import os
from pathlib import Path
import random
import re
from statistics import median
import subprocess
import time

MICROS = 'math calls fields array patch0 patch1 patch3'.split()
MODES = 'base fold range cse all'.split()
TIDE_HOSTS = ('std.core std.shell std.tide tidegarden.commands tidegarden.currents '
              'tidegarden.data tidegarden.model tidegarden.production tidegarden.rays '
              'tidegarden.render tidegarden.setup tidegarden.weather').split()
TIDE_MODS = 'buggy concentrate deepcurrent ebbtide flowmap overreach stormage symbiosis'.split()


def windows_lock():
    import msvcrt
    handle = open('E:/faux-work/bench.lock', 'a+b')
    while True:
        try:
            handle.seek(0)
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            return handle
        except PermissionError:
            time.sleep(1)


def execute(command, mode, **options):
    process = subprocess.run(command, env=dict(os.environ, C32_MODE=mode, **options), capture_output=True)
    if process.returncode:
        raise RuntimeError(process.stderr.decode(errors='replace'))
    return process.stdout.replace(b'\r\n', b'\n'), process.stderr


def run(args):
    suffix = '.exe' if os.name == 'nt' else ''
    micro = args.bin / ('c32-micro' + suffix)
    pipe = args.bin / ('faux-pipeline' + suffix)
    jobs = {case: ([micro, args.inputs / f'{case}.canon', '24'], 24) for case in MICROS}
    for case, directory, modules in [('tide', args.tide, [*TIDE_HOSTS, '--mods', *TIDE_MODS]),
                                     ('voxel', args.voxel, ['std.core','std.shell','wgpu.input','mc.world','--mods'])]:
        if directory:
            script = directory / 'script.json'
            jobs[case] = ([pipe, directory, script, *modules], json.loads(script.read_text())['frames'])
    if args.verify:
        budget_cells = [(0,0), (1,0), (5,0), (5,10), (10,0), (20,1), (20,100),
                        (512,1), (512,100), (1024,10000), (100000,100000)]
        for case in MICROS:
            for budget, fuel in budget_cells:
                command = [*jobs[case][0][:2], '1', str(budget), str(fuel)]
                expected, _ = execute(command, 'base')
                for mode in MODES[1:]:
                    actual, _ = execute(command, mode)
                    if actual != expected:
                        raise ValueError(f'裁判不一致：{case} {budget} {fuel} {mode}')
                    print(json.dumps(dict(case=case, budget=budget, fuel=fuel, mode=mode, result=json.loads(actual))), flush=True)
        return
    expected = {}
    rng = random.Random(32056)
    with windows_lock() if os.name == 'nt' else nullcontext():
        for trial in range(args.rounds):
            order = [(case, mode) for case in jobs for mode in MODES]
            rng.shuffle(order)
            for case, mode in order:
                command, count = jobs[case]
                stdout, stderr = execute(command, mode)
                digest = hashlib.sha256(stdout).hexdigest()
                if expected.setdefault(case, digest) != digest:
                    raise ValueError(f'状态与同组其他进程不同：{case} {mode}')
                frames = [json.loads(line) for line in stdout.splitlines()]
                if case not in MICROS and (len(frames) != count or any(row.get('fault') is not None for row in frames)):
                    raise ValueError(f'整帧未成功完成：{case}')
                ns = int(re.search(rb'C32_NS (\d+)', stderr)[1])
                print(json.dumps(dict(case=case, mode=mode, trial=trial, count=count, ns=ns, sha256=digest)), flush=True)


def summary(paths):
    for path in paths:
        measures = defaultdict(list)
        for line in path.read_text().splitlines():
            row = json.loads(line)
            measures[row['case'], row['mode']].append(row['ns']/1000/row['count'])
        print(path)
        for case in dict.fromkeys(case for case, _ in measures):
            cells = []
            for mode in MODES:
                values = measures[case, mode]
                center = median(values)
                cells.append(f'{center:.1f} ± {median(abs(value-center) for value in values):.1f}')
            print('|'+case+'|'+'|'.join(cells)+'|')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    for name in ('bin', 'inputs', 'tide', 'voxel'):
        parser.add_argument('--'+name, type=Path)
    parser.add_argument('--rounds', type=int, default=7)
    parser.add_argument('--verify', action='store_true')
    parser.add_argument('--summary', nargs='+', type=Path)
    args = parser.parse_args()
    summary(args.summary) if args.summary else run(args)
