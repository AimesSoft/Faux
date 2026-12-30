import argparse
import json
from pathlib import Path
import random
import shlex
import subprocess
from tempfile import TemporaryDirectory


def snapshot(binary, files, frame, mod):
    command = [binary, 'run', '--frames', str(frame), '--dump', *files]
    if mod:
        command.extend(['--mod', mod])
    output = subprocess.run(command, text=True, capture_output=True, timeout=15, check=True).stdout
    state = json.loads(output.splitlines()[-1])
    assert state.pop('mods') == (['empty'] if mod else []), '实际装载的模组不符'
    assert state['frame'] == frame and state['fault'] is None, state
    return state


def difference(binary, host, empty, frame):
    base = snapshot(binary, [host], frame, None)
    added = snapshot(binary, [host], frame, empty)
    return {key: [value, added[key]] for key, value in base.items() if value != added[key]}


def reduce_state(binary, host, empty, frame, delta):
    lines = host.read_text().splitlines(keepends=True)
    width = max(1, len(lines) // 2)
    while width:
        index = 0
        while index < len(lines):
            candidate = lines[:index] + lines[index + width:]
            host.write_text(''.join(candidate))
            try:
                same = difference(binary, host, empty, frame) == delta
            except subprocess.CalledProcessError as error:
                if error.returncode != 1:
                    raise
                same = False
            except AssertionError:
                same = False
            if same:
                lines = candidate
                index = 0
            else:
                index += width
        width //= 2
    host.write_text(''.join(lines))
    assert difference(binary, host, empty, frame) == delta, '缩小后未复现原状态差异'


def archive(binary, host, empty, frame, seed, delta, root):
    reduce_state(binary, host, empty, frame, delta)
    root.mkdir(exist_ok=True)
    number = 1
    while True:
        folder = root / f'{number:04d}'
        try:
            folder.mkdir()
            break
        except FileExistsError:
            number += 1
    (folder / host.name).write_bytes(host.read_bytes())
    (folder / empty.name).write_bytes(empty.read_bytes())
    base = [str(binary.resolve()), 'run', '--frames', str(frame), '--dump', str(folder / host.name)]
    (folder / 'case.json').write_text(json.dumps({
        'seed': seed, 'frame': frame, 'difference': delta,
        'commands': [shlex.join(base), shlex.join([*base, '--mod', str(folder / empty.name)])],
    }, ensure_ascii=False, indent=2) + '\n')
    return folder


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('binary', type=Path)
    parser.add_argument('seed', type=int)
    parser.add_argument('frames', type=int)
    args = parser.parse_args()
    randomizer = random.Random(args.seed)
    batch = '; '.join(f'let initial{index} = spawn(Item {{ n:{index} }})'
                      for index in range(randomizer.randint(2, 6)))
    template = Path(__file__).with_name('src').joinpath('live.fox').read_text()
    body = template.replace('BATCH', batch).replace('OFFSET', str(randomizer.randrange(12)))
    with TemporaryDirectory() as temp:
        host, empty = (Path(temp) / name for name in ('sample.fox', 'empty.fox'))
        host.write_text(body.replace('LIMIT', str(randomizer.randint(6, 14))))
        empty.write_text('module empty : sim\n')
        for frame in range(args.frames + 1):
            delta = difference(args.binary, host, empty, frame)
            if delta:
                folder = archive(args.binary, host, empty, frame, args.seed, delta, Path(__file__).resolve().with_name('found'))
                raise SystemExit(f'第 {frame} 帧状态不符：{folder}')
    print(f'种子 {args.seed}：通过 {args.frames + 1} 组装载快照对照')


if __name__ == '__main__':
    main()
