"""复用同一生成器的种子、原生比较器和 Lean 前端，保留各自的观察范围。"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


def run(command):
    return subprocess.run(command, capture_output=True, text=True, timeout=60)


def main():
    parser = argparse.ArgumentParser()
    for name in ('target', 'front', 'output'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--count', type=int, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir='/tmp') as directory, args.output.open('w') as report:
        scratch = Path(directory)
        script = scratch/'script.json'
        script.write_text(json.dumps(dict(frames=3)))
        for seed in range(args.count):
            observed = run([args.target/'faux-differential', scratch, str(seed), str(seed+1)])
            observed.check_returncode()
            record = json.loads(observed.stdout.splitlines()[0]); files = []
            for name, text in record['sources']:
                path = scratch/name; path.write_text(text)
                if files: files.append('--mod')
                files.append(path)
            front = run([args.front,'check',*files]); row = dict(seed=seed,front=front.returncode)
            if front.returncode: row['frontError'] = front.stderr
            if len(files) == 1:
                native = run([args.target/'program','compare',scratch,script,scratch,'sample'])
                if native.returncode:
                    row['nativeError'] = native.stderr
                else:
                    result = json.loads(native.stdout)
                    row['native'] = {key: result[key] for key in ('snapshots','attempts','native_regions','interpreted_segments','fault')}
            print(json.dumps(row,ensure_ascii=False), file=report, flush=True)


if __name__ == '__main__': main()
