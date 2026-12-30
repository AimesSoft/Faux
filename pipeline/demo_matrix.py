"""用 release 测试逐帧核对模组组合；同批次中断后可复用已通过的记录。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import time


ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--jobs', type=int, choices=range(1, 17), default=1)
    parser.add_argument('--frames', type=int, default=2000)
    parser.add_argument('--masks', type=int, nargs='+', choices=range(256), default=range(256))
    args = parser.parse_args()
    if args.frames < 1:
        parser.error('帧数必须为正')
    env = dict(os.environ, CARGO_TARGET_DIR=os.environ.get('CARGO_TARGET_DIR', '/tmp/N11-target'),
               N10_DEMO_FRAMES=str(args.frames), RUST_TEST_THREADS='1')
    build = subprocess.check_output(['cargo', 'test', '-j1', '--locked', '--offline', '--release', '--manifest-path',
                                     ROOT/'pipeline/Cargo.toml', '--test', 'demo', '--no-run',
                                     '--message-format=json'], env=env, text=True)
    binary, = [Path(record['executable']) for record in map(json.loads, build.splitlines())
               if record.get('executable') and record['target']['name'] == 'demo']
    digest = hashlib.sha256(binary.read_bytes())
    for folder in ['std', 'bench/stream/base', 'bench/stream/mods']:
        for source in sorted((ROOT/folder).glob('*.fox')):
            digest.update(str(source.relative_to(ROOT)).encode() + b'\0' + source.read_bytes() + b'\0')
    directory = args.output / f'{digest.hexdigest()}-{args.frames}'
    directory.mkdir(parents=True, exist_ok=True)

    def check(mask):
        receipt = directory / f'{mask}.json'
        if receipt.exists():
            previous = json.loads(receipt.read_text())
            if previous['match']:
                return previous
        start = time.monotonic()
        log = directory / f'{mask}.log'
        with log.open('w') as output:
            code = subprocess.run([binary, '--exact', 'demo_600_frames', '--nocapture'],
                                  stdout=output, stderr=subprocess.STDOUT,
                                  env=dict(env, N10_DEMO_MASK=str(mask))).returncode
        elapsed = time.monotonic() - start
        text = log.read_text()
        summary = re.search(fr'模组掩码 {mask}：(\d+) 次逐帧对照一致', text)
        fault = re.search(fr'模组掩码 {mask}：第 (\d+) 次尝试，故障 (.+)', text)
        count = int(summary[1]) if summary else 0
        result = dict(mask=mask, match=code == 0 and bool(summary) and
                      (count == args.frames or bool(fault and int(fault[1]) == count)),
                      frames=count, fault=json.loads(fault[2]) if fault else None, seconds=elapsed)
        pending = receipt.with_suffix('.tmp')
        pending.write_text(json.dumps(result, ensure_ascii=False) + '\n')
        pending.replace(receipt)
        print(json.dumps(result, ensure_ascii=False), flush=True)
        return result

    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        rows = list(pool.map(check, dict.fromkeys(args.masks)))
    passed = [row for row in rows if row['match']]
    times = [row['seconds'] for row in passed]
    print(json.dumps(dict(groups=len(rows), matched=len(passed), faults=sum(row['fault'] is not None for row in passed),
                          median=statistics.median(times) if times else None, maximum=max(times, default=None))))
    return len(passed) != len(rows)


if __name__ == '__main__':
    raise SystemExit(main())
