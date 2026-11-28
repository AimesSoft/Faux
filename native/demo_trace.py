import argparse
import json
import os
from pathlib import Path
import struct
import subprocess

from demo_verify import compiler_frames, equal, run
from program_verify import ROOT, OUTPUT, modules


def main():
    parser = argparse.ArgumentParser(description='静态原生程序直接逐帧对照参考会话')
    parser.add_argument('--frames', type=int, default=2000)
    parser.add_argument('--image', default='sealed-only')
    args = parser.parse_args()
    out = OUTPUT / 'demo-with-tasks'
    target = Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/N6-program-target')) / 'release'
    sources = [ROOT / 'std' / f'{name}.fx' for name in ('core', 'shell', 'tide')] + sorted((ROOT / 'demo/src/game').glob('*.fx'))
    names = modules(sources)
    config = json.loads(json.loads((out / 'static/linked.json').read_text())['program'].splitlines()[0])
    decls = {f'{module}::{decl["id"]["name"]}': decl for module in names
             for decl in json.loads((out / f'{module}.json').read_text())['decls']}

    def dump(ty, value):
        shape = config['layouts'][ty]
        if isinstance(shape, str):
            return value
        kind, data = next(iter(shape.items()))
        if kind == 'Number':
            if data == 'Fix':
                return value / 2**32
            if data in ('F32', 'F64'):
                width = 4 if data == 'F32' else 8
                return struct.unpack('<f' if width == 4 else '<d', value.to_bytes(width, 'little'))[0]
            return value
        if kind == 'Record':
            if '$tag' in data:
                return {decls[ty]['members'][value['$tag']]['name']: []}
            if ty.startswith('tuple<'):
                return [dump(data[str(index)], value[str(index)]) for index in range(len(data))]
            return {name: dump(layout, value[name]) for name, layout in data.items()}
        if kind == 'Sum':
            tag, payload = next(iter(value.items()))
            if ty.startswith('optional<'):
                return None if tag == 'none' else dump(data[tag], payload)
            fields = dump(data[tag], payload)
            return {tag: [] if data[tag] == 'unit' else fields if data[tag].startswith('tuple<') else [fields]}
        if kind in ('Array', 'FixedArray'):
            return [dump(data if kind == 'Array' else data[0], item) for item in value]
        if kind == 'RegistryMap':
            return [[key, dump(data[1], value[key])] for key in config['layouts'][data[0]]['RegistryId'] if key in value]
        if kind == 'Map':
            return [[int(key), dump(data, value[key])] for key in sorted(value, key=int)]
        if kind == 'RegistryId':
            return value
        raise ValueError(f'未知打印布局：{ty}')

    # 注册表是链接期常量；只取封闭程序的零帧注册表，不取裁判的世界或任务。
    init = out / 'registry-only.json'
    init.write_text('{"frames":0}')
    registries = json.loads(run(target / 'faux-pipeline', out, init, *names, '--mods'))['registries']
    process = subprocess.Popen([out / 'static' / args.image, str(args.frames)], stdout=subprocess.PIPE,
                               text=True, env=dict(os.environ, N6_TRACE='1'))
    count = 0
    try:
        for expected in compiler_frames(target / 'libfaux_web.dylib', sources, args.frames):
            actual = json.loads(process.stdout.readline())
            actual['registries'] = registries
            actual['mods'] = []
            actual['resources'] = {decls[key]['id']['name']: dump(config['resources'][key][0], val)
                                   for key, val in actual['resources'].items()}
            actual['entities'] = [dict(id=int(born), **{decls[key]['id']['name']: dump(config['components'][key], val)
                                   for key, val in fields.items()}) for born, fields in sorted(actual['entities'].items(), key=lambda row: int(row[0]))]
            actual['events'] = [dict(type=decls[key]['id']['name'], data=dump(key, val)) for key, val in actual['events']]
            if not equal(actual, expected):
                bad = [key for key in actual.keys() | expected.keys() if key not in actual or key not in expected or not equal(actual[key], expected[key])]
                raise ValueError(f'第 {count+1} 帧不同：{bad}')
            count += 1
            if count % 100 == 0:
                print(f'已直接核对 {count} 帧', flush=True)
        if process.stdout.readline() or process.wait() or count != args.frames:
            raise ValueError('两侧帧数不一致或原生程序异常退出')
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait()
    result = dict(frames=count, image=args.image, source='静态原生 vs 编译器参考会话')
    (out / f'direct-{count}.json').write_text(json.dumps(result, ensure_ascii=False) + '\n')


if __name__ == '__main__':
    main()
