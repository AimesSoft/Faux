"""用同一组生成的程序对照源码、装载管线、VM、全量原生和两种增量策略。"""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from program_verify import check_dispatch, delivery_coverage, equal, faults


def compare(generator, program, work, seed, extended):
    env = dict(os.environ, FAUX_CHECK_TYPED_VM='1')
    for option in ('FAUX_EXTENDED', 'FAUX_FRONT_ONLY', 'FAUX_CORE_BATCH', 'FAUX_NATIVE_BATCH', 'FAUX_ARCH_HASH'):
        env.pop(option, None)
    if extended:
        env['FAUX_EXTENDED'] = '1'
    # 单个种子时，生成器返回实际参与执行的全部输入和三帧对照。
    generated = subprocess.check_output([generator, work, str(seed), str(seed + 1)], env=env, text=True)
    case = json.loads(generated.splitlines()[0])
    outputs = case['outputs']
    if case['seed'] != seed:
        raise ValueError('生成器返回的种子不同')
    # 扩展组在 fix 的上下界生成移位表达式，语言只允许整数移位。
    source = case['sources'][0][1]
    if extended and 'let value:fix' in source and ('value <<' in source or 'value >>' in source):
        errors = outputs.get('reject', [])
        if len(errors) != 1 or not errors[0].endswith('移位的两边都应当是整数'):
            raise ValueError(f'未按预期拒绝定点移位 {errors}')
        return '前端拒绝', None
    if case['class'] != 'equal' or outputs['fast'] != {'Ok': None}:
        raise ValueError(f'源码、管线或 VM 对照失败 {outputs}')

    names = []
    for name, text in case['sources']:
        (work / name).write_text(text, encoding='utf-8')
        names.append(name)
    modes = ['interpreter', 'jit']
    if len(names) > 1:
        names.insert(1, '--mods')
        modes.append('native')
    script = work / 'script.json'
    script.write_text(json.dumps(dict(frames=3, inputs=[[], [], []], budget=200000000, fuel=5000000, depth=1024)))
    result = subprocess.check_output([program, 'compare-delivery', work, script, work / 'delivery', *names], text=True)
    row = json.loads(result)
    if not row['counted']:
        raise ValueError('需要使用 --features faux-vm/count 构建 program')
    check_dispatch(row, modes)
    actual = faults(row['interpreter']['outcome']['snapshot'])
    reference = faults(outputs['reference'][-1])
    if not equal(actual, reference):
        raise ValueError(f'最终快照与独立源码执行不同 {actual} / {reference}')
    return ('增量一致' if 'native' in modes else '全原生一致'), row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('generator', type=Path)
    parser.add_argument('program', type=Path)
    parser.add_argument('--start', type=int, default=0)
    parser.add_argument('--count', type=int, default=96, help='普通组和扩展组各自的种子数')
    args = parser.parse_args()
    if args.start < 0 or args.count < 1:
        parser.error('起始种子须非负，种子数须为正')
    generator = args.generator.resolve(strict=True)
    program = args.program.resolve(strict=True)
    outcomes, coverage = Counter(), Counter()
    for extended in (False, True):
        for seed in range(args.start, args.start + args.count):
            with TemporaryDirectory(prefix='faux-generated-') as directory:
                try:
                    kind, row = compare(generator, program, Path(directory), seed, extended)
                except Exception as error:
                    raise RuntimeError(f'生成程序对照失败，seed={seed} extended={extended}') from error
            outcomes[kind] += 1
            coverage.update(delivery_coverage({seed: (kind, row)}))
    print(json.dumps(dict(outcomes=outcomes, coverage=coverage), ensure_ascii=False))


if __name__ == '__main__':
    main()
