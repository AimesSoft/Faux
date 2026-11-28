"""逐帧比较无实体、无模组的模拟负载；只按已链接布局解码定点数。"""
import json
from pathlib import Path
import sys


def compare(directory):
    spec = json.loads((directory / 'out/linked.json').read_text())
    config = json.loads(spec['program'].splitlines()[0])
    script = json.loads((directory / 'inputs.json').read_text())
    if [len(frame) for frame in spec['inputs']] != [len(frame) for frame in script['inputs']]:
        raise ValueError('两侧输入数不同')

    def decode(layout, value):
        shape = config['layouts'][layout]
        if shape == {'Number': 'Fix'}:
            return value / 2**32
        if isinstance(shape, dict) and 'Record' in shape:
            return {key: decode(shape['Record'][key], item) for key, item in value.items()}
        return value

    changed = []
    with (directory / 'ref.trace').open() as ref, (directory / 'sim.trace').open() as native:
        initial = json.loads(next(ref))
        setup = json.loads((directory / 'setup.json').read_text())
        resources = {key.rsplit('::', 1)[1]: decode(config['resources'][key][0], value)
                     for key, value in setup['resources'].items() if not key.startswith('$literal:')}
        if resources != initial['resources'] or setup['frame'] != 0 or setup['entities'] or initial['entities']:
            raise ValueError('开局世界不一致')
        previous = initial['resources']['terrain']['blocks']
        for frame in range(1, script['frames'] + 1):
            expected, actual = json.loads(next(ref)), json.loads(next(native))
            actual['resources'] = {key.rsplit('::', 1)[1]: decode(config['resources'][key][0], value)
                                   for key, value in actual['resources'].items()}
            if actual['entities'] != {} or expected['registries'] or expected['mods']:
                raise ValueError('该比较器只适用于无实体、无注册表、无模组的输入')
            actual.update(entities=[], registries={}, mods=[])
            if actual != expected or actual['frame'] != frame:
                raise ValueError(f'第 {frame} 帧不一致：{[key for key in expected if expected[key] != actual.get(key)]}')
            blocks = expected['resources']['terrain']['blocks']
            if blocks != previous:
                changed.append(frame)
            previous = blocks
        if ref.readline() or native.readline():
            raise ValueError('对照窗口之后还有快照')
    return dict(frames=script['frames'], changed_block_frames=changed)


if __name__ == '__main__':
    print(json.dumps(compare(Path(sys.argv[1]))))
