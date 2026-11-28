"""在同一个计时锁里交替运行两种静态镜像，记录各轮与机器忙闲。"""
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys


def ticks():
    if sys.platform != 'linux':
        return None
    values = list(map(int, Path('/proc/stat').read_text().splitlines()[0].split()[1:9]))
    return sum(values), values[3] + values[4]


def main():
    control, sealed, reference, *sources = sys.argv[1:]
    samples = {control: [], sealed: []}
    busy = []
    for index in range(5):
        before = ticks()
        for binary in [(control, sealed), (sealed, control)][index % 2]:
            result = subprocess.run([binary, '120'], env=dict(os.environ, N6_WARMUP='20'),
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
            if json.loads(result.stdout)['frame'] != 120:
                raise ValueError('计时轮未提交全部帧')
            samples[binary].append(int(result.stderr) / 100e6)
        if before:
            total, idle = ticks()
            busy.append(1 - (idle - before[1]) / (total - before[0]))
    ref = json.loads(subprocess.check_output([reference, *sources]))
    results = dict(control=samples[control], lto=samples[sealed],
                   reference=[value / ref['timed'] / 1e6 for value in ref['reference_ns']])
    print(json.dumps(dict(ms=results, median_ms={k: median(v) for k,v in results.items()},
                          host_busy=busy, load=os.getloadavg(), cpus=os.cpu_count()), indent=2))


if __name__ == '__main__':
    main()
