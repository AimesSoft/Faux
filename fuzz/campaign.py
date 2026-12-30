"""Run isolated semantic regression cases with a reproducible seed range."""
import argparse
import collections
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def corpus():
    for folder in ('std', 'bench/stream', 'conformance'):
        for path in sorted((ROOT / folder).rglob('*.fox')):
            yield str(path.relative_to(ROOT)), path.read_bytes()
    fence = re.compile(r'^ {0,3}(`{3,}|~{3,})(.*)$')
    for path in sorted((ROOT / 'docs/src').rglob('*.md')):
        opened = None
        for number, line in enumerate(path.read_text().splitlines(keepends=True), 1):
            match = fence.match(line.rstrip('\r\n'))
            if opened is None and match:
                opened, language = match.groups()
                start, lines = number, []
            elif opened and match and match[1].startswith(opened) and not match[2].strip():
                if language.strip().split()[:1] == ['fx']:
                    yield f'{path.relative_to(ROOT)}:{start}', ''.join(lines).encode()
                opened = None
            elif opened:
                lines.append(line)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--start', type=int, default=0)
    parser.add_argument('--count', type=int, default=100)
    parser.add_argument('--jobs', type=int, default=4)
    parser.add_argument('--timeout', type=float, default=10)
    options = parser.parse_args()
    binary = options.binary.resolve()

    def cases():
        for label, text in corpus():
            yield 'parse', label, ['parse'], text
        for seed in range(options.start, options.start + options.count):
            yield 'live', seed, ['live', str(seed)], None
            yield 'legacy', seed, [str(seed), '1'], None

    def run(case):
        kind, label, args, data = case
        try:
            proc = subprocess.run([binary, *args], input=data, capture_output=True, timeout=options.timeout)
        except subprocess.TimeoutExpired:
            return kind, label, 'timeout', 0
        if proc.returncode:
            return kind, label, proc.stderr.decode(errors='replace').strip(), 0
        output = proc.stdout.decode().strip()
        return kind, label, output if kind == 'parse' else 'ok', int(output) if kind == 'live' else 0

    totals = collections.Counter()
    frames = failures = 0
    with ThreadPoolExecutor(options.jobs) as pool:
        for kind, label, status, steps in pool.map(run, cases()):
            if status not in ('true', 'false', 'ok'):
                print(kind, label, status, flush=True)
                failures += 1
                status = 'failure'
            totals[kind, status] += 1
            frames += steps
    print(dict(totals), 'live case-frames:', frames)
    raise SystemExit(bool(failures))


if __name__ == '__main__':
    main()
