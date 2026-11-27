import argparse
import json
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from campaign import corpus


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('binary', type=Path)
    parser.add_argument('--count', type=int, default=256)
    parser.add_argument('--jobs', type=int, default=15)
    args = parser.parse_args()
    cases = [(label, seed, text) for seed, (label, text) in enumerate(corpus())]
    cases.extend(('生成器', seed, None) for seed in range(args.count))

    def run(case):
        label, seed, text = case
        command = [args.binary, 'syntax', str(seed)]
        if text is None:
            command.append('generated')
        result = subprocess.run(command, input=text, capture_output=True, timeout=10)
        if result.returncode:
            raise RuntimeError(f'{label}，种子 {seed}：{result.stderr.decode()}')
        return json.loads(result.stdout)

    with ThreadPoolExecutor(args.jobs) as pool:
        totals = list(map(sum, zip(*pool.map(run, cases))))
    print(f'语料 {len(cases)-args.count}，生成种子 {args.count}，分类计数 {totals}')


if __name__ == '__main__':
    main()
