"""在同一进程序列中复测七项基准。"""
import argparse
from contextlib import nullcontext
import json
import os
from pathlib import Path
import random
import subprocess
import time


def windows_lock(path):
    import msvcrt

    deadline = time.monotonic() + 1800
    while time.monotonic() < deadline:
        handle = None
        try:
            handle = path.open('a+b')
            handle.seek(0)
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            return handle
        except PermissionError:
            if handle is not None:
                handle.close()
            time.sleep(1)
    raise TimeoutError(f'等待共享计时锁超时：{path}')


def windows_load():
    probe = r'''
$ErrorActionPreference = 'Stop'
$cpu = @(Get-CimInstance Win32_Processor | ForEach-Object { $_.LoadPercentage })
if (!$cpu.Count -or $cpu -contains $null) { throw '无法读取 CPU 负载' }
$jobs = @(Get-Process | Where-Object { $_.ProcessName -match '^(demo($|-)|program$|faux-vm$|c34_check$|c34_micro$|c32_check$|rustc$|cargo$|clang(-cl)?$|lld-link$|link$)' } | Select-Object -ExpandProperty ProcessName)
@{cpu_percent = ($cpu | Measure-Object -Maximum).Maximum; jobs = $jobs} | ConvertTo-Json -Compress
'''
    sample = json.loads(subprocess.check_output(
        ['powershell', '-NoProfile', '-NonInteractive', '-Command', probe], text=True))
    if sample['cpu_percent'] >= 15 or sample['jobs']:
        raise SystemExit('5600G 未空闲，整批不产生计时数据：' + json.dumps(sample))
    return sample['cpu_percent']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('inputs', type=Path)
    parser.add_argument('results', type=Path)
    parser.add_argument('--lua', type=Path)
    parser.add_argument('--lock', type=Path)
    parser.add_argument('--full', type=Path)
    parser.add_argument('--library', type=Path)
    parser.add_argument('--old', type=Path)
    parser.add_argument('--old-mode', choices=('proved', 'tuned'), action='append')
    args = parser.parse_args()
    windows = os.name == 'nt'
    if windows and args.lock is None:
        parser.error('Windows 计时必须传入共享锁文件')
    checks = json.loads(args.results.read_text(encoding='utf-8'))['checks']
    rng = random.Random(3407)
    count = 20400
    cases = 'math calls fields array patch0 patch1 patch3'.split()
    if args.full and args.library:
        parser.error('--full 和 --library 只能选一个')
    modes = ('full' if args.full or args.library else 'proved', 'vm') + (('lua',) if args.lua else ())
    if args.old:
        modes += tuple('old_' + mode for mode in dict.fromkeys(args.old_mode or ('proved', 'tuned')))
    elif args.old_mode:
        parser.error('--old-mode 需要 --old')
    if windows:
        windows_load()
    samples = []
    with windows_lock(args.lock) if windows else nullcontext():
        for trial in range(9):
            before = windows_load() if windows else None
            jobs = [(case, mode) for case in cases for mode in modes]
            rng.shuffle(jobs)
            batch = []
            for case, mode in jobs:
                if mode == 'lua':
                    cmd = ['luajit', '-joff', args.lua, case, str(count)]
                elif mode == 'full':
                    if args.library:
                        cmd = [args.library.resolve(), args.inputs / f'{case}.canon', str(count)]
                    else:
                        cmd = [args.full.resolve(), args.inputs / f'{case}.canon', args.inputs / f'{case}.c34.json', str(count)]
                elif mode.startswith('old_'):
                    cmd = [args.old.resolve(), args.inputs / f'{case}.exec', str(count)]
                else:
                    cmd = [args.binary.resolve(), args.inputs / f'{case}.exec', str(count)]
                result = subprocess.check_output(cmd, env=dict(os.environ, ASM_MODE=mode.removeprefix('old_')), encoding='utf-8', stderr=subprocess.PIPE)
                if mode == 'lua':
                    ns, total = map(int, result.split())
                else:
                    row = json.loads(result)
                    ns, total = row['ns'], row['total']
                assert total == checks[case][-1] * (count // 17) % 1000003, (case, mode, total)
                batch.append(dict(trial=trial, case=case, mode=mode, ns=ns, count=count, total=total, seed=3407))
            if windows:
                after = windows_load()
                for row in batch:
                    row.update(cpu_before_percent=before, cpu_after_percent=after)
            samples.extend(batch)
    for row in samples:
        print(json.dumps(row))


if __name__ == '__main__':
    main()
