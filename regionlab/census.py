import argparse
import csv
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

LLVM = Path('/opt/homebrew/opt/llvm/bin')
CORE = Path('fixture-core')  # 旧版 families.py 等只读取封存的核心形。
KINDS = ('function', 'task', 'system', 'action')


def text_sizes(directory):
    obj = directory / 'sealed.o'
    subprocess.run(['clang', '-O3', '-Wno-override-module', '-c', directory / 'image.ll',
                    '-o', obj], check=True)
    if sys.platform == 'darwin':
        listing = subprocess.check_output(['nm', '-n', obj], text=True)
        offsets = [(int(address, 16), symbol) for address, symbol in re.findall(
            r'^([\da-f]+) T _(region\d+)$', listing, re.M)]
        sections = subprocess.check_output(['xcrun', 'llvm-objdump', '-h', obj], text=True)
        end = int(re.search(r'__text\s+([\da-f]+)', sections)[1], 16)
        counts = {symbol: following - address for (address, symbol), (following, _) in
                  zip(offsets, offsets[1:] + [(end, '')])}
    else:
        listing = subprocess.check_output(['nm', '-S', '--defined-only', obj], text=True)
        counts = {name: int(size, 16) for size, name in
                  re.findall(r'^\w+ ([\da-f]+) T (region\d+)$', listing, re.M)}
    return {name: counts[f'region{index}'] for name, (index, _) in
            json.loads((directory / 'map.json').read_text()).items()}


def trees(core=CORE, sources=()):
    anchors = {}
    for source in sources:
        text = source.read_text()
        module = re.search(r'^module\s+([\w.]+)', text, re.M)[1]
        anchors[module] = set(re.findall(r'#(\w+)', text))
    for path in sorted(core.glob('*.json')):
        module = json.loads(path.read_text())
        if 'decls' not in module or module['pkg'].startswith('std.'):
            continue
        names = anchors.get(module['pkg'], set())
        for decl in module['decls']:
            if decl['kind'] not in KINDS:
                continue
            name = module['pkg'] + '::' + decl['id']['name']
            body = decl['body']
            if body:
                yield name, body['root'], body['nodes'], names, True
            defaults = decl.get('defaultNodes', [])
            for param in decl['api']['params']:
                if param['defaultRoot']:
                    yield name + '/default/' + param['key'], param['defaultRoot'], defaults, names, False


def report(core, directory, sources):
    actual = text_sizes(directory)
    groups = []
    for name, root, nodes, anchors, body in trees(core, sources):
        if name not in actual:
            continue
        lookup = {node['key']: node for node in nodes}
        rows = []

        def visit(key, parent, nest):
            node = lookup[key]
            kind = node['op'] if isinstance(node['op'], str) else next(iter(node['op']))
            if kind == 'loop':
                nest = (*nest, key)
            count = 1 + sum(visit(edge['child'], key, nest) for edge in node['edges'])
            rows.append(dict(name=name, key=key, parent=parent, kind=kind, subtree=count,
                             outer=nest[0] if nest else '', depth=len(nest), anchor=key in anchors,
                             boundary=key == root and body))
            return count

        size = visit(root, '', ())
        assert len(set(row['key'] for row in rows)) == size
        sizes = {row['key']: row['subtree'] for row in rows}
        for row in rows:
            row['nest_nodes'] = sizes.get(row['outer'], 0)
        groups.append((name, size, rows))
    with (directory / 'nodes.csv').open('w') as stream:
        writer = csv.DictWriter(stream, list(groups[0][2][0]))
        writer.writeheader()
        for _, _, rows in groups:
            writer.writerows(rows)
    actual = {name: actual[name] for name, _, _ in groups}
    slope = sum(actual.values()) / sum(size for name, size, _ in groups if name in actual)
    base = sum(actual.get(name, size * slope) for name, size, _ in groups)
    result = {}
    for mode in ('all', 'anchor', 'call', 'boundary'):
        totals = [[0, base] for _ in range(3)]
        edge_totals = [[0, base] for _ in range(3)]
        selected = 0
        for name, size, rows in groups:
            byte = actual.get(name, size * slope) / size
            lookup = {row['key']: row for row in rows}
            sites = [row for row in rows if mode == 'all' or mode == 'anchor' and row['anchor'] or
                     mode == 'call' and row['kind'] == 'apply' or mode == 'boundary' and row['boundary']]
            selected += len(sites)
            for strategy, total in enumerate(totals):
                shells = set()
                edge_shells = set()
                versions = 0
                units = 0
                for row in sites:
                    if strategy == 2:
                        versions += 1
                        units += size
                        continue
                    if strategy == 1 and row['outer']:
                        versions += 1
                        units += row['nest_nodes']
                        row = lookup[row['outer']]
                    while row['parent']:
                        edge_shells.add((row['parent'],row['key']))
                        row = lookup[row['parent']]
                        shells.add(row['key'])
                total[0] += versions + len(shells)
                total[1] += byte * (units + len(shells))
                edge_totals[strategy][0] += versions + len(edge_shells)
                edge_totals[strategy][1] += byte * (units + sum(lookup[parent]['subtree'] - lookup[child]['subtree'] for parent,child in edge_shells))
        result[mode] = dict(sites=selected, models=[dict(extra_versions=count,ratio=length/base) for count,length in edge_totals],
                            compact_shell_assumption=[dict(extra_versions=count,ratio=length/base) for count,length in totals])
    output = dict(functions=len(groups), nodes=sum(size for _, size, _ in groups), text_bytes=actual,
                  extrapolated_bytes_per_node=slope, estimated_base=base, estimates=result,
                  artifact_sha256={p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in core.glob('*.json') if p.name!='script.json'})
    (directory / 'census.json').write_text(json.dumps(output, indent=2))
    return output


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('core', type=Path)
    parser.add_argument('directory', type=Path)
    parser.add_argument('sources', type=Path, nargs='+')
    args = parser.parse_args()
    print(json.dumps(report(args.core, args.directory, args.sources)))
