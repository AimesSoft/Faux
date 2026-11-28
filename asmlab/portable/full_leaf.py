"""从真实入口样本提取无世界副作用的标量区域，两端保留同一执行形。"""
import argparse
import json
from pathlib import Path


OPS = {'Local', 'Field', 'Resource', 'Read', 'Int', 'Numeric', 'Convert', 'Builtin', 'Copy', 'Mark', 'Jump', 'Branch', 'Return'}
SUFFIX = {'Check': 'Check', 'Saturate': 'Sat', 'Wrap': 'Wrap'}
MASK = 2**64 - 1


def scalar(layout):
    if layout == 'Bool':
        return 'bool', None
    if layout == 'I32':
        return 'i32', 'Check'
    number = layout.get('Number', {}).get('Integer') if isinstance(layout, dict) else None
    if number and number['bits'] in (8, 16, 32, 64):
        return ('i' if number['signed'] else 'u') + str(number['bits']), number['overflow']
    raise ValueError(f'未支持的叶区布局：{layout}')


def dominates(steps):
    indices = {site: index for index, (site, _, _) in enumerate(steps)}
    predecessors = [[] for _ in steps]
    for index, (_, name, operands) in enumerate(steps):
        successors = ([indices[operands]] if name == 'Jump' else [indices[x] for x in operands[1:]]
                      if name == 'Branch' else [] if name == 'Return' else [index + 1])
        for target in successors:
            if target <= index:
                raise ValueError('叶区控制流含回边')
            predecessors[target].append(index)
    verified = []
    for index, incoming in enumerate(predecessors):
        if index and not incoming:
            raise ValueError('叶区包含不可达操作')
        verified.append({index} | (set.intersection(*(verified[x] for x in incoming)) if incoming else set()))
    return verified


def lower(config, header, steps, entry, expected, opcode):
    layouts = config['layouts']
    if header['lower'] is not None or any(name not in OPS for _, name, _ in steps):
        raise ValueError('非标量叶区')
    types = dict(header['signature']['params']) | header['slots']
    owner = entry['state']['task']['segments'][0]['owner']
    storage, literals, paths, initial, code = {}, {}, {}, [], []
    dominators = dominates(steps)

    def flat(layout, prefix=()):
        shape = layouts[layout]
        if isinstance(shape, dict) and 'Record' in shape:
            return [(leaf, ty) for field, ty in shape['Record'].items() for leaf, ty in flat(ty, prefix + (field,))]
        scalar(shape)
        return [(prefix, layout)]

    def words(slot):
        return storage[slot]

    def place(slot):
        root, prefix = path_of(slot)
        return {path[len(prefix):]: offset for path, offset in words(root).items() if path[:len(prefix)] == prefix}

    def path_of(slot):
        defined, root, prefix = paths[slot]
        if defined not in dominators[index] or defined == index:
            raise ValueError(f'位置绑定不支配使用点：{slot}')
        return root, prefix

    def bind(slot, root, prefix=()):
        if slot in paths:
            raise ValueError(f'位置格重新绑定：{slot}')
        paths[slot] = index, root, prefix

    for slot, desc in types.items():
        mode, layout = next(iter(desc.items()))
        if mode not in ('Value', 'Inout'):
            raise ValueError(f'未支持的叶区格模式：{mode}')
        storage[slot] = {}
        for path, _ in flat(layout):
            storage[slot][path] = len(initial)
            initial.append(0)
    args = []
    for slot, desc in header['signature']['params']:
        if 'Value' not in desc:
            raise ValueError('叶区需要值实参')
        value = entry['state']['task']['segments'][0]['slots'][slot]['Data']
        args.append(value)
        for path, offset in words(slot).items():
            part = value
            for field in path:
                part = part[field]
            initial[offset] = int(part) & MASK
    starts, branches, sites = {}, [], []
    frozen = dict((root['Resource'], cell) for root, cell in entry['state']['world']['roots'] if 'Resource' in root)
    for index, (site, name, args_op) in enumerate(steps):
        starts[site] = len(code)

        node, ordinal = site.rsplit(':', 1)

        def emit(handler, phase=0, **fields):
            code.append(dict(opcode=opcode[handler], site=len(sites), **fields))
            sites.append(dict(node=node, ordinal=int(ordinal) + phase))

        if name in ('Local', 'Copy', 'Read'):
            dst, src = args_op
            if name == 'Local':
                bind(dst, dst)
            source = place(src) if name == 'Read' else words(src)
            for path, offset in words(dst).items():
                emit('Copy', dst=offset, left=source[path], flags=1)
        elif name == 'Resource':
            dst, key = args_op
            if not key.startswith('$literal:'):
                raise ValueError(f'叶区访问非字面量资源：{key}')
            value = config['resources'][key][1]
            literals[key] = config['resources'][key]
            bind(dst, dst)
            if layouts[config['resources'][key][0]] == {'Record': {}} and value == {} and not words(dst):
                if frozen[key]['body'] != {'Record': {}}:
                    raise ValueError(f'单元字面量快照不符：{key}')
            else:
                if frozen[key]['body'] != {'Scalar': value} or len(words(dst)) != 1:
                    raise ValueError(f'字面量快照不符：{key}')
                emit('Int', dst=words(dst)[()], imm=int(value) & MASK, flags=1)
        elif name == 'Field':
            dst, src, field = args_op
            root, prefix = path_of(src)
            bind(dst, root, prefix + (field,))
            emit('Mark')
        elif name == 'Int':
            dst, value = args_op
            emit('Int', dst=words(dst)[()], imm=value & MASK, flags=1)
        elif name == 'Numeric':
            dst, op, left, right = args_op
            tag, policy = scalar(layouts[types[left]['Value']])
            handler = f'{op}_{tag}' if op in ('Eq', 'Ne', 'Lt', 'Le', 'Gt', 'Ge') else f'{op}_{tag}_{SUFFIX[policy]}'
            emit(handler, dst=words(dst)[()], left=words(left)[()], right=words(right)[()])
        elif name == 'Convert':
            dst, src = args_op
            source, _ = scalar(layouts[types[src]['Value']])
            target, policy = scalar(layouts[types[dst]['Value']])
            emit(f'Convert_{source}_{target}_{SUFFIX[policy]}', dst=words(dst)[()], left=words(src)[()])
        elif name == 'Builtin':
            dst, builtin, [src], charge = args_op
            if builtin != 'Abs' or scalar(layouts[types[src]['Value']]) != ('i32', 'Check'):
                raise ValueError(f'未支持的叶区内建：{builtin}')
            if charge:
                emit('Back', phase=1, flags=int(owner is not None), imm=len(code) + 1)
            zero, test = len(initial), len(initial) + 1
            initial.extend((0, 0))
            source, target = words(src)[()], words(dst)[()]
            emit('Lt_i32', dst=test, left=source, right=zero)
            emit('Branch', left=test, imm=len(code) + 1, right=len(code) + 3)
            emit('Sub_i32_Check', phase=2 if charge else 0, dst=target, left=zero, right=source)
            emit('Jump', imm=len(code) + 2)
            emit('Copy', dst=target, left=source, flags=1)
        elif name in ('Jump', 'Branch'):
            if name == 'Branch':
                test, yes, no = args_op
                emit(name, left=words(test)[()])
                branches.append((code[-1], 'imm', yes))
                branches.append((code[-1], 'right', no))
            else:
                emit(name)
                branches.append((code[-1], 'imm', args_op))
        elif name == 'Return':
            emit(name, left=words(args_op)[()], flags=1)
        else:
            emit(name)
        if starts[site] == len(code):
            emit('Mark')
    for instruction, field, target in branches:
        instruction[field] = starts[target]

    result = expected['result']['Ok']['Done']
    scalar(layouts[header['signature']['result']])
    if expected['outbox'] != entry['outbox']:
        raise ValueError('叶区改变了待发布效果')
    entry_world = {key: value for key, value in entry['state']['world'].items() if key != 'clock'}
    exit_world = {key: value for key, value in expected['state']['world'].items() if key != 'clock'}
    if entry_world != exit_world:
        raise ValueError('叶区改变了可见世界')
    return dict(code=code, sites=sites, frame=entry['state']['frame']-1, segment=entry['segment'],
                initial=initial, args=args, budget=entry['budget'], fuel=entry['fuel'],
                owner=owner, result=result,
                end_budget=expected['budget'], end_fuel=expected['fuel']), literals


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('captures', type=Path)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    read = lambda path: json.loads(path.read_text(encoding='utf-8'))
    opcode = {row['name']: row['opcode'] for row in read(args.manifest)}
    args.output.mkdir()
    for game in ('tide', 'voxel'):
        directory = args.captures / game
        config_line, *lines = (directory / 'program.exec').read_text(encoding='utf-8').splitlines()
        config = json.loads(config_line)
        regions = {}
        for line in lines:
            if line.startswith('region '):
                _, name, header = line.split(' ', 2)
                regions[name] = json.loads(header), []
            else:
                regions[name][1].append(line)
        for index, region in enumerate(read(directory / 'regions.json')):
            if region not in {'tidegarden.model::in_bounds', 'tidegarden.model::distance', 'mc.world::in_bounds',
                              'mc.world::voxel_idx', 'mc.world::is_solid', 'mc.world::is_transparent', 'mc.world::compute_biome'}:
                continue
            header, original = regions[region]
            steps = []
            for line in original:
                site, _, name, *operands = line.split(' ', 3)
                steps.append((site, name, json.loads(operands[0]) if operands else None))
            entry = read(directory / f'{index}.entry.json')
            if entry['state']['task']['segments'][0]['layer']:
                raise ValueError('叶区不接受层入口')
            image, literals = lower(config, header, steps, entry, read(directory / f'{index}.exit.json'), opcode)
            if region == 'tidegarden.model::distance':
                image['faults'] = read(directory / 'distance-edges.json')
            prefix = args.output / f'{game}-{index}'
            minimal = dict(config, entry='c34-root', resources=literals, components={}, installed=[], before_resume=None)
            root = {'signature': {'params': [], 'result': 'i32'}, 'slots': {'v': {'Value': 'i32'}}}
            if image['owner'] is not None:
                root['owner'] = image['owner']
            prefix.with_suffix('.exec').write_text('\n'.join([json.dumps(minimal, ensure_ascii=False, separators=(',', ':')),
                'region c34-root ' + json.dumps(root, separators=(',', ':')), 'setup:0 - Int ["v",0]', 'setup:1 - Return "v"',
                f'region {region} ' + json.dumps(header, separators=(',', ':')), *original])+'\n', encoding='utf-8')
            prefix.with_suffix('.json').write_text(json.dumps(dict(image, region=region)), encoding='utf-8')


if __name__ == '__main__':
    main()
