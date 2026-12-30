"""在固定快照上运行同一批制品；缩小后仍须保留同一种分歧。"""
import argparse
from collections import Counter
from decimal import Decimal
import json
from pathlib import Path
import re
import subprocess
import tempfile


def run(command):
    return subprocess.run(command, text=True, capture_output=True, timeout=60)


def load(text):
    return json.loads(text, parse_float=Decimal)


def same(left, right):
    if isinstance(left, bool) or isinstance(right, bool):
        return type(left) is type(right) and left == right
    if isinstance(left, list):
        return isinstance(right, list) and len(left) == len(right) and all(same(a, b) for a, b in zip(left, right))
    if isinstance(left, dict):
        return isinstance(right, dict) and left.keys() == right.keys() and all(same(value, right[key]) for key, value in left.items())
    return left == right


def normalized(frames):
    def fault(record):
        return None if record is None else [record[key] for key in ('kind', 'frame', 'segment', 'semanticSite')]
    return [{**frame, 'fault': fault(frame['fault']), 'viewErrors': list(map(fault, frame['viewErrors']))} for frame in frames]


def evaluate(binary, lean, scratch, sources):
    paths = []
    for name, text in sources:
        path = scratch / name
        path.write_text(text)
        paths.append(path)
    reference = run([binary, scratch, 'replay', *paths])
    if reference.returncode:
        return '未执行', [reference.stdout, reference.stderr]
    result = load(reference.stdout)
    if 'pipeline' not in result:
        return '未执行', [reference.stdout]
    script = scratch / 'script.json'
    script.write_text(json.dumps(dict(frames=3, inputs=[], budget=10000000, fuel=5000000, depth=1024)))
    actual = run([lean, script, *(scratch / (text.split()[1] + '.json') for _, text in sources)])
    if actual.returncode:
        return '拒绝:' + actual.stderr.strip(), [reference.stdout, actual.stdout, actual.stderr]
    frames = normalized([load(line) for line in actual.stdout.splitlines()]); keys = []
    for engine in ('reference', 'pipeline'):
        expected = normalized(result[engine]); differences = set()
        if len(expected) != len(frames): differences.add('帧数')
        for left, right in zip(expected, frames):
            differences.update(key for key in left.keys() | right.keys() if key not in left or key not in right or not same(left[key], right[key]))
        if differences: keys.append(engine + ':' + ','.join(sorted(differences)))
    return ';'.join(keys) or '一致', [reference.stdout, actual.stdout, actual.stderr]


def reduce_case(sources, matches):
    for index in reversed(range(1, len(sources))):
        trial = sources[:index] + sources[index+1:]
        if matches(trial): sources = trial
    for pattern in (r'[^\n]*\n|[^\n]+$', r'\s+|[\w.]+|[^\w\s]'):
        for index, (name, text) in enumerate(sources):
            tokens = re.findall(pattern, text); width = max(1, len(tokens)//2)
            while width:
                offset = 0
                while offset + width <= len(tokens):
                    smaller = tokens[:offset] + tokens[offset+width:]
                    trial = sources.copy(); trial[index] = (name, ''.join(smaller))
                    if matches(trial): tokens = smaller; sources = trial
                    else: offset += 1 if width == 1 else width
                width //= 2
    return sources


def main():
    parser = argparse.ArgumentParser(); parser.add_argument('binary', type=Path); parser.add_argument('lean', type=Path); parser.add_argument('output', type=Path)
    parser.add_argument('--start', type=int, default=0); parser.add_argument('--end', type=int, default=120); parser.add_argument('--conformance', type=Path); args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True); counts = Counter()
    with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
        scratch = Path(tmp)
        def cases():
            for seed in range(args.start, args.end):
                record = run([args.binary, scratch, str(seed), str(seed+1)]); record.check_returncode()
                yield str(seed), json.loads(record.stdout.splitlines()[0])['sources']
            if args.conformance:
                for host in sorted(args.conformance.glob('numbers/*/host.fox')):
                    text = host.read_text()
                    for value in (0, 1, 7):
                        edited, changed = re.subn(r'(?<![\w.])\d+(?![\w.])', str(value), text, count=1)
                        if changed and edited != text: yield str(host.parent.name) + ':' + str(value), [('host.fox', edited)]
        for seed, sources in cases():
            key, outputs = evaluate(args.binary,args.lean,scratch,sources)
            if counts[key] == 0 and key not in ('一致','未执行'):
                out = args.output / str(len(counts)); out.mkdir()
                (out/'original.json').write_text(json.dumps([seed,sources],ensure_ascii=False))
                reduced = reduce_case(sources, lambda trial: evaluate(args.binary,args.lean,scratch,trial)[0] == key)
                for name,text in reduced: (out/name).write_text(text)
                final, outputs = evaluate(args.binary,args.lean,scratch,reduced); assert final == key
                for name,text in zip(('rust.json','lean.jsonl','lean.stderr'), outputs): (out/name).write_text(text)
                (out/'script.json').write_bytes((scratch/'script.json').read_bytes())
                (out/'modules.json').write_text(json.dumps([name for name,_ in reduced]))
            counts[key] += 1
        (args.output/'counts.json').write_text(json.dumps(counts,ensure_ascii=False,indent=2))


if __name__ == '__main__': main()
