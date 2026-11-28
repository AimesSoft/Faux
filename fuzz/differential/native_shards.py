"""每个进程独占制品目录；只发布完整分片，重启后从已完成分片接续。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('binary', type=Path)
    parser.add_argument('directory', type=Path)
    for name in ('start', 'end', 'workers'):
        parser.add_argument(name, type=int)
    args = parser.parse_args()
    args.directory.mkdir(parents=True, exist_ok=True)

    def run(start):
        end = min(start + 250, args.end)
        result = args.directory/f'{start}.jsonl'
        if not result.exists():
            temp = result.with_suffix('.part')
            with temp.open('w') as stream:
                subprocess.run([args.binary, args.directory/f'case-{start}', str(start), str(end)],
                               stdout=stream, env=dict(os.environ, FAUX_NATIVE_BATCH='1'), check=True)
            row = json.loads(temp.read_text().splitlines()[-1])
            assert (row['start'], row['end'], sum(row['counts'].values())) == (start, end, end-start)
            temp.rename(result)

    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        list(pool.map(run, range(args.start, args.end, 250)))


if __name__ == '__main__':
    main()
