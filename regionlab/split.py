import json
import re


def targets(text):
    return list(map(int, re.findall(r'label %b(\d+)', text)))


def reachable(steps):
    labels = {site['node'] + ':' + str(site['ordinal']): pc for pc, (site, _) in enumerate(steps)}
    seen, pending = set(), [0]
    while pending:
        pc = pending.pop()
        if pc in seen:
            continue
        seen.add(pc)
        operation = steps[pc][1]
        kind, args = next(iter(operation.items())) if isinstance(operation, dict) else (operation, None)
        if kind in ('Back', 'Jump'):
            pending.append(labels[args])
        elif kind == 'Branch':
            pending.extend(labels[label] for label in args[1:])
        elif kind not in ('Return', 'Todo'):
            pending.append(pc + 1)
            if kind in ('AdvanceFrozen', 'AdvanceInput', 'ProbeComponentPlace', 'ProbePlace', 'AdvanceQuery', 'AdvanceArray'):
                pending.append(labels[args[-1]])
    return sorted(seen)


def render(module, symbol, steps, nodes, root, patch_pc, mode, edit, *, site_key=None):
    signature = rf'define i32 @region{symbol}\([^\n]+\)'
    match = re.search(rf'({signature}) \{{\n(.*?)\n\}}', module, re.S)
    header, original = match.groups()
    blocks = {int(key): body for key, body in re.findall(r'^b(\d+):\n(.*?)(?=^b\d+:\n|\Z)', original, re.S | re.M)}
    pcs = reachable(steps)
    primary = {pc: index + 1 for index, pc in enumerate(pcs)}
    owners = {primary[pc]: pc for pc in pcs}
    for pc in pcs:
        pending = targets(blocks[primary[pc]])
        while pending:
            dest = pending.pop()
            if dest not in owners:
                owners[dest] = pc
                pending.extend(targets(blocks[dest]))
    assert set(owners) == set(blocks) - {0}
    edits = [] if site_key is not None else patch_pc if isinstance(patch_pc, list) else [(patch_pc,edit)]
    if mode != 'sealed':
        for pc, change in edits:
            change(blocks, owners, pc, primary)
    if mode in ('sealed', 'ideal'):
        body = ''.join(f'b{key}:\n{text.rstrip()}\n' for key, text in blocks.items())
        return module[:match.start()] + header + ' {\n' + body + '}' + module[match.end():], []

    lookup = {node['key']: node for node in nodes}
    parent = {edge['child']: node['key'] for node in nodes for edge in node['edges']}
    def ancestry(key):
        # 游标、调用和复合赋值拆出的执行步仍属于同一源码节点。
        key = re.split(r'\$(?:callFn:|cursor:|target:|read)', key, maxsplit=1)[0]
        while key in lookup:
            yield key
            if key == root:
                break
            key = parent[key]
    chains = [list(ancestry(site_key))] if site_key is not None else [list(ancestry(json.loads(steps[pc][0]['node'])[1])) for pc,_ in edits]
    loops = [next((key for key in reversed(chain) if lookup[key]['op']=='loop'),None) for chain in chains]
    layers = set()
    for chain, loop in zip(chains,loops):
        assert chain[-1] == root
        if mode == 'dedicated':
            layers.add(chain[0])
        elif mode == 'hybrid' and loop and loops.count(loop)==1:
            layers.update([chain[0], *chain[chain.index(loop):-1]])
        else:
            layers.update(chain[:-1])
    layers = sorted(layers,key=lambda key:(-len(list(ancestry(key))),key))

    # 按本次生成的入口保存参数，旧样本只有指针，现有 ABI 还传递 i64。
    arguments = re.findall(r'(ptr|i64) %a(\d+)', header)
    assert [int(index) for _,index in arguments] == list(range(header.count('%a')))
    offset = len(arguments)
    slots = []
    def alloc(match):
        nonlocal offset
        name, count = match.groups()
        slots.append(f'  {name} = getelementptr i64, ptr %frame, i64 {offset}\n')
        offset += int(count or 1)
        return ''
    blocks[0] = re.sub(r'^  (%v\d+) = alloca i64(?:, i64 (\d+))?\n', alloc, blocks[0], flags=re.M)
    frontier = []
    original_next = {key: targets(text) for key, text in blocks.items()}
    selected = []
    order = []
    for key in layers:
        group = {label for label, pc in owners.items() if key in ancestry(json.loads(steps[pc][0]['node'])[1])}
        if site_key==key and not group:
            raise ValueError('该子树没有独立执行步')
        if not group or group in selected:
            continue
        entries = {dest for label, dests in original_next.items() if label not in group for dest in dests if dest in group}
        if len(entries)!=1:
            raise ValueError(f'节点 {key} 的执行形有 {len(entries)} 个入口')
        entry = entries.pop()
        exits = sorted({dest for label in group for dest in original_next[label] if dest not in group})
        order.append((key, group, entry, exits))
        selected.append(group)

    helpers = []
    tables = []
    def argument(index):
        return f'  %arg{index} = getelementptr i64, ptr %frame, i64 {index}\n'
    def body(group, entry, exits, inner):
        parts = []
        children = [child for child in frontier if child['group'] <= group]
        for label in sorted(group.difference(*(child['group'] for child in children))):
            parts.append(f'b{label}:\n' + blocks[label].rstrip() + '\n')
        for child in children:
            index=child['id']
            parts.append(f'b{child["entry"]}:\n  %target{index} = load ptr, ptr @slot{index}\n'
                         f'  %exit{index} = call i32 %target{index}(ptr %frame)\n  switch i32 %exit{index}, label %leave{index} [\n')
            for dest in child['exits']:
                parts.append(f'    i32 {dest + 16}, label %b{dest}\n')
            parts.append(f'  ]\nleave{index}:\n  ret i32 %exit{index}\n')
        for dest in exits:
            parts.append(f'b{dest}:\n  ret i32 {dest + 16}\n')
        prologue = ''.join(argument(index) + (f'  %a{index} = load {ty}, ptr %arg{index}\n' if inner else
                           f'  store {ty} %a{index}, ptr %arg{index}\n') for ty,index in arguments)
        return ('entry:\n' + ('' if inner else f'  %frame = alloca i64, i64 {offset}\n') +
                prologue + ''.join(slots) + f'  br label %b{entry}\n' + ''.join(parts))
    for index, (key, group, entry, exits) in enumerate(order):
        helpers.append(f'define internal i32 @part{index}(ptr %frame) {{\n' + body(group, entry, exits, True) + '}\n')
        tables.append(f'@slot{index} = global ptr @part{index}\n')
        frontier = [child for child in frontier if not child['group'] <= group]
        frontier.append(dict(group=group, entry=entry, exits=exits, id=index))
    host = header + ' {\n' + body(set(blocks), 0, [], False) + '}\n'
    return module[:match.start()] + host + ''.join(helpers + tables) + module[match.end():], [row[0] for row in order]


def literal(blocks, owners, pc, primary):
    block = primary[pc]
    def change(match):
        return f'store i64 {int(match[1]) + 1}, ptr'
    blocks[block], count = re.subn(r'store i64 (-?\d+), ptr', change, blocks[block])
    assert count == 1
