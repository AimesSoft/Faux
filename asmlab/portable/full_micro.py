"""将七项封闭基准的执行形降为 C34 镜像。"""
import json
from pathlib import Path
import sys

from full import STABLE, typed_handlers
from full_blocks import select
from full_traces import select_traces


def lower(path, manifest):
    rows = path.read_text(encoding='utf-8').splitlines()
    cfg = json.loads(rows[0])
    regions = {}
    for line in rows[1:]:
        if line.startswith('region '):
            _, name, header = line.split(' ', 2)
            steps = []
            regions[name] = json.loads(header), steps
        else:
            site, _, name, *args = line.split(' ', 3)
            steps.append((site, name, json.loads(args[0]) if args else None))

    def width(ty):
        layout = cfg['layouts'][ty]
        if isinstance(layout, str) or 'Number' in layout:
            return 1
        return len(layout['Record']) if 'Record' in layout else 64 if layout == {'Array': 'i32'} else 0

    slots, stride = {}, 0
    for name, (header, steps) in regions.items():
        types = dict(header['signature']['params']) | header['slots']
        offsets = {}
        offset = 0
        for slot, item in types.items():
            mode, ty = next(iter(item.items()))
            offsets[slot] = offset, ty
            offset += (width(ty) if mode == 'Value' else 2) or 1
        slots[name] = offsets
        stride = max(stride, offset)

    opcode = {item['name']: item['opcode'] for item in manifest}
    typed = typed_handlers()
    if 'StableField' in opcode:
        typed.update(STABLE)
    words, resources, pages, code, sites = [], {}, [], [], []
    addresses, relocs = {}, []

    def flat(ty, value):
        layout = cfg['layouts'][ty]
        if layout == {'Array': 'i32'}:
            assert len(value) == width(ty)
            return value
        if isinstance(layout, dict) and 'Record' in layout:
            return [value[key] for key in sorted(layout['Record'])]
        assert layout in ('I32', 'Bool')
        return [int(value)]

    for key, (ty, value) in cfg['resources'].items():
        if width(ty):
            resources[key] = len(words), width(ty)
            words.extend(flat(ty, value))

    active = set()
    depths = {}

    def region(name, owned):
        header, steps = regions[name]
        owned = owned or header.get('owner') is not None
        key = name, owned
        if key in depths:
            return key
        assert key not in active, '封闭基准不得递归'
        active.add(key)
        callees = {}
        for site, op, args in steps:
            if op in ('Call', 'Next'):
                target = args[1] if op == 'Call' else header['lower']
                callees[site] = region(target, owned)
        depths[key] = 1 + max((depths[callee] for callee in callees.values()), default=0)
        active.remove(key)

        def loc(slot):
            return slots[name][slot][0]

        def ty(slot):
            return slots[name][slot][1]

        def emit(op, **args):
            node, ordinal = site.rsplit(':', 1)
            if 'Stable'+op in opcode:
                assert args['flags'] == 1
                op = 'Stable'+op
            code.append({'opcode': opcode[op], 'site': int(ordinal), **args})
            sites.append({'node': node, 'ordinal': int(ordinal)})

        def bind(dst, word):
            emit('Int', dst=dst, flags=1, imm=word)
            emit('Int', dst=dst+1, flags=1, imm=1)

        static = {}
        addresses[key, None] = len(code)
        for site, op, args in steps:
            addresses[key, site] = len(code)
            if op == 'Int':
                emit(op, dst=loc(args[0]), flags=1, imm=args[1] & ((1 << 64)-1))
            elif op in ('Add', 'Less', 'Arithmetic32', 'Numeric'):
                dst, *rest = args
                if op in ('Arithmetic32', 'Numeric'):
                    kind = rest.pop(0)
                if op == 'Numeric':
                    assert ty(rest[0]) == ty(rest[1]) == 'fix'
                    op = f'{kind}_fix'
                elif op == 'Arithmetic32':
                    op = f'{kind}_i32_Check'
                emit(op, dst=loc(dst), left=loc(rest[0]), right=loc(rest[1]))
            elif op == 'Convert':
                dst, src = args
                emit(f'Convert_{ty(src)}_{ty(dst)}', dst=loc(dst), left=loc(src))
            elif op == 'Resource':
                dst, root = args
                static[dst] = resources[root][0]
                bind(loc(dst), static[dst])
            elif op == 'Read':
                dst, src = args
                if width(ty(dst)) == 1:
                    emit(op, dst=loc(dst), left=loc(src), flags=1)
                else:
                    assert ty(dst) == 'Ints' and src in static
                    temp = stride
                    for offset in range(width(ty(dst))):
                        bind(temp, static[src]+offset)
                        emit(op, dst=loc(dst)+offset, left=temp, flags=1)
            elif op == 'Write':
                dst, src = args
                assert width(ty(src)) == 1
                emit(op, dst=loc(dst), left=loc(src), flags=1)
            elif op == 'PackRecord':
                dst, fields = args
                assert sorted(fields) == sorted(cfg['layouts'][ty(dst)]['Record'])
                for offset, field in enumerate(sorted(fields)):
                    assert width(ty(fields[field])) == 1
                    emit('Copy', dst=loc(dst)+offset, left=loc(fields[field]), flags=1)
            elif op == 'Local':
                dst, src = args
                assert name == cfg['entry'] and all(row[1] != 'Back' for row in steps[:steps.index((site, op, args))])
                size = width(ty(src))
                static[dst] = len(words)
                words.extend([0]*size)
                for offset in range(size):
                    bind(loc(dst), static[dst]+offset)
                    emit('Write', dst=loc(dst), left=loc(src)+offset, flags=1)
                bind(loc(dst), static[dst])
                if ty(dst) == 'Ints':
                    pages.append([static[dst], 1, size])
            elif op == 'Field':
                dst, src, field = args
                offset = sorted(cfg['layouts'][ty(src)]['Record']).index(field)
                emit(op, dst=loc(dst), left=loc(src), flags=1, imm=offset)
            elif op == 'Index':
                dst, src, index = args
                page = next(i for i, row in enumerate(pages) if row[0] == static[src])
                emit(op, dst=loc(dst), right=loc(index), flags=1, imm=page)
            elif op in ('Copy',):
                dst, src = args
                assert width(ty(dst)) == width(ty(src)) == 1
                emit(op, dst=loc(dst), left=loc(src), flags=1)
            elif op in ('Call', 'Next'):
                callee = callees[site]
                parameters = regions[callee[0]][0]['signature']['params']
                dst, actual = args[0], args[-1]
                assert sorted(actual) == sorted(param for param, _ in parameters)
                for param, kind in parameters:
                    assert kind == {'Value': 'i32'}
                    emit('Copy', dst=stride+2+slots[callee[0]][param][0], left=loc(actual[param]), flags=1)
                relocs.append((len(code), 'imm', (callee, None)))
                emit(op, dst=loc(dst), left=stride+2, flags=6+int(owned))
            elif op in ('Back', 'Branch', 'Jump'):
                relocs.append((len(code), 'imm', (key, args[1] if op == 'Branch' else args)))
                if op == 'Branch':
                    relocs.append((len(code), 'right', (key, args[2])))
                emit(op, flags=int(owned), **({'left': loc(args[0])} if op == 'Branch' else {}))
            elif op == 'Return':
                assert ty(args) == 'i32'
                emit(op, left=loc(args), flags=1)
            else:
                raise ValueError(f'封闭基准不支持 {name}:{site} {op}')
        return key

    entry = region(cfg['entry'], False)
    for index, field, dest in relocs:
        code[index][field] = addresses[dest]
    image = dict(code=code, sites=sites, words=words, pages=pages, entry=addresses[entry, None],
                 depth=depths[entry], stride=stride+2, total=resources['total'][0], turn=resources['turn'][0])
    blocks = {tuple(part if isinstance(part, str) else (part[0], tuple(part[1])) for part in item['sequence']): item['opcode']
              for item in manifest if 'sequence' in item}
    if blocks:
        names = {item['opcode']: item['name'] for item in manifest}
        fixed = not isinstance(next(iter(blocks))[0], str)
        for position, seq in list(select(image, names, typed, fixed)):
            if seq in blocks:
                code[position]['opcode'] = blocks[seq]
    traces = {(tuple((pc, op, tuple(values), *extra) for pc, op, values, *extra in rows), end): item['opcode']
              for item in manifest if 'trace' in item for rows, end in [item['trace']]}
    if traces:
        names = {item['opcode']: item['name'] for item in manifest}
        for position, trace in list(select_traces(image, names, typed)):
            if trace in traces:
                code[position]['opcode'] = traces[trace]
    return image


if __name__ == '__main__':
    source, manifest, output = map(Path, sys.argv[1:])
    output.write_text(json.dumps(lower(source, json.loads(manifest.read_text(encoding='utf-8')))), encoding='utf-8')
