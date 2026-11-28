"""随机串行计时，样本内用同一份已核对过的入口反复进入区域。"""
import argparse
from contextlib import nullcontext
import json
import os
from pathlib import Path
import random
import subprocess

from full_baseline import windows_load, windows_lock


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('samples', type=Path)
    parser.add_argument('--lock', type=Path)
    args = parser.parse_args()
    windows = os.name == 'nt'
    if windows and args.lock is None:
        parser.error('Windows 计时必须传入共享锁文件')
    prefixes = sorted(path.with_suffix('') for path in args.samples.glob('*.json'))
    if not prefixes:
        parser.error('没有可计时的入口')
    count, seed = 204000, 3437
    rng = random.Random(seed)
    rows = []
    with windows_lock(args.lock) if windows else nullcontext():
        for trial in range(9):
            before = windows_load() if windows else None
            jobs = [(prefix, mode) for prefix in prefixes for mode in ('full', 'vm')]
            rng.shuffle(jobs)
            batch = []
            for prefix, mode in jobs:
                row = json.loads(subprocess.check_output([args.binary.resolve(), prefix, mode, str(count)], text=True))
                batch.append(dict(row, trial=trial, seed=seed, sample=prefix.name))
            if windows:
                after = windows_load()
                for row in batch:
                    row.update(cpu_before_percent=before, cpu_after_percent=after)
            rows.extend(batch)
    for row in rows:
        print(json.dumps(row))


if __name__ == '__main__':
    main()
