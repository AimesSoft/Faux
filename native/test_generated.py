"""用同一组生成的程序对照源码、装载管线、VM、全量原生和两种增量策略。"""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
from random import Random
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

    return deliver(program, work, write_sources(work, case['sources']), outputs['reference'][-1])


def write_sources(work, sources):
    names = []
    for name, text in sources:
        (work / name).write_text(text, encoding='utf-8')
        names.append(name)
    return names


def deliver(program, work, names, snapshot):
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
    reference = faults(snapshot)
    if not equal(actual, reference):
        raise ValueError(f'最终快照与独立源码执行不同 {actual} / {reference}')
    return ('增量一致' if 'native' in modes else '全原生一致'), row


def named_next(generator, program, work, seed):
    """求值次序与传入槽位有不同的预期值，后端一致也可能一起出错。"""
    rng = Random(seed)
    size = 2 + (seed // 4) % 6
    digits = rng.sample(range(1, 10), size)
    order = list(range(size))
    rng.shuffle(order)
    if order == sorted(order):
        order.reverse()
    at_call = seed % 2
    stop = rng.randrange(size) if seed % 4 >= 2 else None
    fail = 0 if stop is None else digits[order[stop]]
    params = ', '.join(f'p{i}:i32={digit}' for i, digit in enumerate(digits))
    explicit = ', '.join(map(str, digits[:rng.randrange(size + 1)]))
    result = 'p0'
    for i in range(1, size):
        result = f'({result} * 10 + p{i})'
    host = f"""module sample : sim
use std.game.*
phase p
struct Out {{ n:i32, order:i32 }}
var out:Out=default
fn mark(digit:i32)->i32 {{
    if out.n > 0 and digit == {fail} {{ return digit / (digit - digit) }}
    out.order = out.order * 10 + digit
    digit
}}
fn score({params})->i32 {{ {result} }}
fn invoke()->i32 {{ #site score({explicit}) }}
system step in p {{ out.order = 0; out.n += invoke() }}
"""
    target = 'invoke at #site' if at_call else 'score'
    slots = ', '.join(f'v{i}' for i in range(size))
    args = ', '.join(f'p{i}:mark(v{i})' for i in order)
    extension = f"""module ext : sim
use sample.*
patch forward on {target} {{ around({slots}) {{ next({args}) }} }}
"""
    names = write_sources(work, [('sample.fox', host), ('ext.fox', extension)])
    outputs = json.loads(subprocess.check_output(
        [generator, 'oracle', 'replay', *names], cwd=work,
        env=dict(os.environ, FAUX_CHECK_TYPED_VM='1'), text=True))
    frames = outputs.get('reference', [])
    attempts = 3 if stop is None else 2
    if (len(frames) != attempts or len(outputs.get('pipeline', [])) != attempts
            or outputs.get('fast') != {'Ok': None}):
        raise ValueError(f'源码、管线或 VM 未完成预期帧数 {outputs}')
    value = int(''.join(map(str, digits)))
    sequence = int(''.join(str(digits[i]) for i in order))
    for frame, (source, loaded) in enumerate(zip(frames, outputs['pipeline']), 1):
        failed = stop is not None and frame == attempts
        committed = frame - int(failed)
        expected = dict(n=value * committed, order=sequence)
        fault = (source['fault'] or {}).get('kind')
        if (source['resources']['out'] != expected or source['frame'] != committed
                or fault != ('DivideZero' if failed else None) or not equal(faults(source), faults(loaded))):
            raise ValueError(f'第 {frame} 帧期望 {expected}，故障 {failed}，得到 {source} / {loaded}')

    kind, row = deliver(program, work, names, frames[-1])
    # 每次实参求值都要反向调用原有的 mark。故障当帧只执行到触发故障的实参。
    expected_calls = size * 3 if stop is None else size + stop + 1
    counts = row['interpreter']['counts']
    calls = sum(edge['calls'] for edge in counts['bridges'] if edge['key']['target'] == 'sample::mark')
    if counts['native_to_vm'] != attempts or calls != expected_calls:
        raise ValueError(f'前向调用期望 {attempts}，反向调用 mark 期望 {expected_calls}，得到 {counts}')
    return kind, row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('generator', type=Path)
    parser.add_argument('program', type=Path)
    parser.add_argument('--start', type=int, default=0)
    parser.add_argument('--count', type=int, default=96, help='每组的种子数')
    parser.add_argument('--named-next', action='store_true', help='单独生成双向跨界的 next 命名实参组')
    args = parser.parse_args()
    if args.start < 0 or args.count < 1:
        parser.error('起始种子须非负，种子数须为正')
    generator = args.generator.resolve(strict=True)
    program = args.program.resolve(strict=True)
    outcomes, coverage = Counter(), Counter()
    for group in (['named-next'] if args.named_next else ['normal', 'extended']):
        for seed in range(args.start, args.start + args.count):
            with TemporaryDirectory(prefix='faux-generated-') as directory:
                try:
                    if group == 'named-next':
                        kind, row = named_next(generator, program, Path(directory), seed)
                    else:
                        kind, row = compare(generator, program, Path(directory), seed, group == 'extended')
                except Exception as error:
                    raise RuntimeError(f'生成程序对照失败，seed={seed} group={group}') from error
            outcomes[kind] += 1
            coverage.update(delivery_coverage({seed: (kind, row)}))
    print(json.dumps(dict(outcomes=outcomes, coverage=coverage), ensure_ascii=False))


if __name__ == '__main__':
    main()
