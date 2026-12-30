"""从当前编译器生成区域变体并以同一处修改的完整函数为对照。"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from census import report, trees
from split import literal, render

HERE = Path(__file__).resolve().parent
BENCH = HERE.parent / 'bench'
MODES = ('sealed', 'ideal', 'shared', 'hybrid', 'dedicated')
MAC = sys.platform == 'darwin'


def variant(destination, text):
    source = destination.with_suffix('.ll')
    source.write_text(text)
    target = destination.with_suffix('.dylib' if MAC else '.so')
    subprocess.run(['clang', '-O3', '-Wno-override-module', '-fPIC',
                    '-dynamiclib' if MAC else '-shared', source, '-o', target], check=True)
    if MAC:
        listing = subprocess.check_output(['xcrun', 'llvm-objdump', '-h', target], text=True)
        return int(re.search(r'__text\s+([\da-f]+)', listing)[1], 16)
    listing = subprocess.check_output(['size', '-A', target], text=True)
    return int(re.search(r'^\.text\s+(\d+)', listing, re.M)[1])


def compare(tools, output, name, sources, roots, cases):
    work = output / name
    core = work / 'core'
    work.mkdir(parents=True)
    subprocess.run([tools / 'fauxc', 'emit', *sources, '-o', core], check=True)
    command = [tools / 'regionlab', core, work, *roots]
    subprocess.run(command, check=True)
    census = report(core, work, sources)
    print(f"{name} {census['functions']} 个函数，{census['nodes']} 个节点，"
          f"{sum(census['text_bytes'].values())} 字节", flush=True)
    image = (work / 'image.ll').read_text()
    mapping = json.loads((work / 'map.json').read_text())
    bodies = {owner: (nodes, root) for owner, root, nodes, _, body in trees(core, sources) if body}
    for owner, value in cases:
        symbol, steps = mapping[owner]
        nodes, root = bodies[owner]
        # 限定为该函数里唯一的源码整数，不能选中降级时生成的步或内联副本。
        keys = {node['key'] for node in nodes if not node['key'].isdigit()
                and node['op'] == {'lit': {'v': value}}}
        pc, = [index for index, (site, op) in enumerate(steps)
               if 'Int' in op and op['Int'][1] == value
               and json.loads(site['node'])[0] == owner and json.loads(site['node'])[1] in keys]
        variants = work / (owner.split('::')[-1] + '-' + str(value))
        variants.mkdir()
        sizes = {}
        for mode in MODES:
            text, layers = render(image, symbol, steps, nodes, root, pc, mode, literal)
            if mode in MODES[2:]:
                assert layers, (owner, mode, '未拆分区域')
            sizes[mode] = dict(layers=layers, image_text=variant(variants / mode, text))
        (variants / 'sizes.json').write_text(json.dumps(sizes, indent=2))
        env = dict(os.environ, REGIONLAB_VARIANTS=str(variants), REGIONLAB_ROOT=roots[0],
                   REGIONLAB_REPS='1', REGIONLAB_ORDER=','.join(MODES), REGIONLAB_BUDGET='2000000000')
        if name == 'stream':
            env.update(REGIONLAB_COUNT='32', REGIONLAB_KIND='0')
        for fault in [False, True]:
            if fault:
                env.update(REGIONLAB_BUDGET='15', REGIONLAB_REPS='0')
            rows = subprocess.check_output(command, env=env, text=True)
            (variants / ('faults.jsonl' if fault else 'results.jsonl')).write_text(rows)
            results = {item['mode']: item for item in map(json.loads, rows.splitlines())}
            assert len(results) == len(MODES)
            expected = results['ideal']
            if fault:
                assert expected['fault'][0] == 'Abandoned'
            else:
                assert expected['fault'] is None and results['sealed']['fault'] is None
                assert expected['state'] != results['sealed']['state'], (owner, value, '修改没有生效')
            for mode in MODES[2:]:
                assert results[mode]['state'] == expected['state'], (owner, mode)
                assert results[mode]['fault'] == expected['fault']
        print(f"  {owner} {value} → {value+1}，拆分后的状态和故障与完整函数一致", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tools', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    for name, owner, value in [('math', 'tick', 17), ('fields', 'tick', 1),
                               ('array', 'tick', 3), ('calls', 'mix', 3)]:
        sources = [BENCH / 'faux' / file for file in ['common.fox', name + '.fox']]
        compare(args.tools, args.output, name, sources, ['kernel::tick'], [('kernel::' + owner, value)])
    sources = [BENCH / 'stream/base' / (name + '.fox') for name in ['data', 'model', 'transform']]
    compare(args.tools, args.output, 'stream', sources + [HERE / 'fixture.fox'],
            ['lab::run', 'lab::prepare', 'stream.transform::ingest'],
            [('lab::score', 1), ('lab::score', 5), ('lab::score', 7),
             ('stream.transform::gain', 2), ('stream.transform::update', 2),
             ('stream.transform::update', 100)])


if __name__ == '__main__':
    main()
