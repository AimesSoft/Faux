"""把独占指令地址按内联符号及字节码处理分支归类。"""

from collections import Counter
import json
import re
import subprocess

COLUMNS = ('值复制/释放', '位置', '调用/返回', '数值', '迭代/实体', '帧/任务', '分配器', '分派/其余VM', '其他')


def instructions(source):
    result = {}
    current = ''
    for number, line in enumerate(source.splitlines(), 1):
        match = re.match(r'                Instr::(\w+)', line)
        if match:
            current = match[1]
        elif line.startswith('            }'):
            current = ''
        result[number] = current
    return result


def category(trace, ops):
    for line in trace.splitlines():
        if any(word in line for word in ('::clone', 'drop_in_place', 'memcpy', 'memmove', '::drop::')):
            return COLUMNS[0]
        if any(word in line.lower() for word in ('malloc', 'alloc::alloc::', 'realloc', '_free', ':free')):
            return COLUMNS[6]
        if re.search(r'Machine::(place|find|find_mut|store|tag|install)::', line):
            return COLUMNS[1]
        if re.search(r'Machine::(frame|charge|metered)::', line):
            return COLUMNS[2]
        if re.search(r'vm::(binary|fit|convert|wide)::', line):
            return COLUMNS[3]
        if re.search(r'Machine::(advance|open|row|candidates)::', line):
            return COLUMNS[4]
        if '::Session::' in line or 'Machine::task' in line:
            return COLUMNS[5]
        if 'Machine::execute' in line:
            loc = re.search(r'vm\.rs:(\d+)', line)
            op = ops.get(int(loc[1])) if loc else None
            for index, names in [(1, 'Local Field Index Component Resource Inner Load LoadField Store Put TryLoad Exists'),
                                 (2, 'Call Extern Ret Sub Back Unwind'), (3, 'Bin Neg Convert AdjustInt FinishInt'),
                                 (4, 'Iter Next Spawn Destroy Attach Detach Has'), (5, 'Start Schedule Yield')]:
                if op and op in names.split():
                    return COLUMNS[index]
            return COLUMNS[7]
    return COLUMNS[7] if 'Machine::' in trace else COLUMNS[8]


def summarize(cli, cases, target, root):
    logs = {case: (target / f'{case}.pcs').read_text().splitlines() for case in cases}
    addresses = sorted({pc for samples in logs.values() for pc in samples if pc.startswith('0x')})
    output = subprocess.check_output(['atos', '-o', cli, '-offset', '-i', '-d', '@@'],
                                     input='\n'.join(addresses) + '\n', text=True)
    symbols = dict(zip(addresses, output.strip().removesuffix('@@').strip().split('\n@@\n'), strict=True))
    ops = instructions((target / 'snapshot/src/vm.rs').read_text())
    report = {}
    print('| 负载 | 样本 | ' + ' | '.join(COLUMNS) + ' |')
    for case, samples in logs.items():
        traces = Counter(symbols.get(pc, pc) for pc in samples)
        counts = Counter()
        for trace, weight in traces.items():
            counts[category(trace, ops)] += weight
        report[case] = {'samples': len(samples), 'counts': counts, 'top': traces.most_common(12)}
        print(f'| {case} | {len(samples)} | ' + ' | '.join(f'{counts[key]*100/len(samples):.0f}' for key in COLUMNS) + ' |')
    (root / 'profile.json').write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
