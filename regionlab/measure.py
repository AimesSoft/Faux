import itertools
import json
import random
import statistics
import subprocess
import sys
from pathlib import Path


def distribution(values):
    center = statistics.median(values)
    return [center, statistics.median(abs(value - center) for value in values)]


def main():
    register = sys.argv[1:] in (['register'], ['status'])
    status = sys.argv[1:] == ['status']
    binary = 'boundary-status' if status else 'boundary-register' if register else 'boundary'
    macros = (['-DREGISTER_WORK'] if register else []) + (['-DCHECK_STATUS'] if status else [])
    subprocess.run(['xcrun', 'clang', '-O3', *macros, 'boundary.c', 'boundary.S', '-o', binary], check=True)
    rng = random.Random(193)
    rows = {}
    for repeat in range(11):
        cases = list(itertools.product(range(2), repeat=2))
        rng.shuffle(cases)
        for inner, native in cases:
            output = subprocess.check_output(['./'+binary, str(inner), str(native), str(repeat % 2)], text=True)
            samples = [list(map(int, line.split())) for line in output.splitlines()]
            delta = [sum((2 * selected - 1) * pair[index] for selected, *pair in samples) /
                     (4 * 3000000 * (8 if inner else 1)) for index in range(2)]
            rows.setdefault(f'{inner},{native}', []).append(dict(raw=samples, delta=delta))
    result = {key: [distribution(values) for values in zip(*(row['delta'] for row in group))]
              for key, group in rows.items()}
    Path(binary+'.json').write_text(json.dumps(dict(summary=result, samples=rows), indent=1))
    print(result)


if __name__ == '__main__':
    main()
