"""在同一 VM 快照中交错比较潮庭生成核心的两种接线及纯 Rust。"""
import argparse
import json
from pathlib import Path
import random
import re
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('before', 'after', 'program', 'systems'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--rust-after', action='store_true', help='从候选二进制运行纯 Rust 对照')
    args = parser.parse_args()
    if args.before.read_bytes() == args.after.read_bytes():
        parser.error('前后两个二进制相同')
    systems = args.systems.read_text().split()
    rng = random.Random(3438)
    for trial in range(5):
        modes = ['before', 'after', 'rust']
        rng.shuffle(modes)
        for mode in modes:
            binary = args.after if mode == 'after' or (mode == 'rust' and args.rust_after) else args.before
            command = [binary.resolve(), args.program.resolve(), 'tidegarden.setup::new_game', '660', *systems]
            if mode == 'rust':
                command.append('--rust')
            log = subprocess.check_output(command, encoding='utf-8')
            frames, median, low, high = re.search(r'稳态 (\d+) 帧，中位数 ([\d.]+) ms/帧；P10 ([\d.]+)；P90 ([\d.]+)', log).groups()
            mean = re.search(r'稳态均值 ([\d.]+) ms/帧', log)[1]
            root = re.search(r'advance_ns (\d+)', log)
            root_ns = int(root[1]) if root else None
            entries = int(re.search(r'整函数入口 (\d+)', log)[1])
            print(json.dumps(dict(trial=trial, mode=mode, frames=int(frames), median_ms=float(median),
                p10_ms=float(low), p90_ms=float(high), mean_ms=float(mean), advance_ns=root_ns, entries=entries)), flush=True)


if __name__ == '__main__':
    main()
