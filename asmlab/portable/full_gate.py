"""检查同一批随机排程中的七项性能门槛。"""
import argparse
import json
from pathlib import Path
from statistics import median


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('samples', type=Path)
    args = parser.parse_args()
    rows = [json.loads(line) for line in args.samples.read_text(encoding='utf-8').splitlines()]
    trials = set(range(9))
    passed = True
    for case in 'math calls fields array patch0 patch1 patch3'.split():
        times = {}
        mad = {}
        required = ('full', 'old_proved', 'old_tuned')
        optional = tuple(mode for mode in ('vm', 'lua') if any(row['mode'] == mode for row in rows))
        for mode in required + optional:
            samples = [row for row in rows if row['case'] == case and row['mode'] == mode]
            if len(samples) != len(trials) or {row['trial'] for row in samples} != trials:
                parser.error(f'{case}/{mode} 缺少完整九轮样本')
            if any(row['count'] != 20400 or row['seed'] != 3407 for row in samples):
                parser.error(f'{case}/{mode} 样本配置不一致')
            values = [row['ns'] / row['count'] / 1000 for row in samples]
            times[mode] = median(values)
            mad[mode] = median(abs(value - times[mode]) for value in values)
        ratio = times['full'] / min(times['old_proved'], times['old_tuned'])
        passed &= ratio <= 1.10
        print(json.dumps(dict(case=case, medians_us=times, mad_us=mad, ratio=ratio, passed=ratio <= 1.10)))
    return 0 if passed else 1


if __name__ == '__main__':
    raise SystemExit(main())
