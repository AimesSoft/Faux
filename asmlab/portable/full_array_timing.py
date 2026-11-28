"""随机串行比较数组段的页借用与逐元素借用。"""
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
    parser.add_argument('manifest', type=Path)
    parser.add_argument('--lock', type=Path)
    args = parser.parse_args()
    windows = os.name == 'nt'
    if windows and args.lock is None:
        parser.error('Windows 计时必须传入共享锁文件')
    seed = 3434
    rng = random.Random(seed)
    modes = ['read-page', 'read-single', 'write-page', 'write-single']
    results = []
    with windows_lock(args.lock) if windows else nullcontext():
        for trial in range(9):
            before = windows_load() if windows else None
            rng.shuffle(modes)
            batch = []
            for mode in modes:
                output = subprocess.check_output([args.binary.resolve(), args.manifest, '--array-window', mode, '3000'])
                batch.append(dict(json.loads(output), trial=trial, seed=seed))
            if windows:
                after = windows_load()
                for row in batch:
                    row.update(cpu_before_percent=before, cpu_after_percent=after)
            results.extend(batch)
    for row in results:
        print(json.dumps(row))


if __name__ == '__main__':
    main()
