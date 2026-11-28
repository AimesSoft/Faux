"""给闭合镜像预编译有界路径；调层和回边仍逐次检查。"""

import re

from full_blocks import OPERANDS, STRAIGHT, select


def select_traces(image, names, typed):
    code = image['code']

    def name(position):
        return names[code[position]['opcode']]

    def row(position, op, *extra):
        return (position, op, tuple(code[position].get(field, 0) for field in OPERANDS), *extra)

    for start, _ in select(image, names, typed):
        position, pending, trace = start, [], []
        while len(trace) < 64:
            op = name(position)
            ins = code[position]
            if op in STRAIGHT or op in typed:
                trace.append(row(position, op))
                position += 1
            elif op in ('Call', 'Next') and ins['flags'] in (6, 7):
                pending.append(position)
                trace.append(row(position, 'EnterDirect'))
                position = ins['imm']
            elif op == 'Return' and pending and ins['flags'] == 1:
                call = pending.pop()
                trace.append(row(position, 'ReturnDirect', code[call]['left'], code[call]['dst']))
                position = call+1
            elif op == 'Back' and not pending:
                head = ins['imm']
                if name(head) == 'Less' and name(head+1) == 'Branch' and code[head+1]['imm'] == start:
                    trace.extend((row(position, op), row(head, 'Less'), row(head+1, 'BranchLoop')))
                    break
                trace.append(row(position, op))
                break
            elif op in ('Branch', 'Jump', 'Return', 'Back'):
                trace.append(row(position, op))
                break
            else:
                break
        if len(trace) > 1:
            yield start, (tuple(trace), position)


def trace_body(trace, inline, typed, cached):
    rows, end = trace
    code = []
    loop = rows[-1][1] == 'BranchLoop'
    cached = cached and loop and not any(op in ('EnterDirect', 'ReturnDirect') for _, op, *_ in rows)
    if loop:
        code.append('loop:')
    constants = {}
    for position, op, values, *extra in rows:
        code.extend(('{', f'ins=ctx->code+{position};'))
        dst, _, right, _, _, flags, imm = values
        if op == 'EnterDirect':
            text = '''CHARGE_AT(ins->flags&1,ins->site+1);
                ctx->links[ctx->depth++]=(Link){ctx->offset,(u32)(ins-ctx->code)+1,ins->dst};
                ctx->offset+=ins->left; frame+=ins->left;'''
        elif op == 'ReturnDirect':
            stride, dst = extra
            text = f'''const u64 result=frame[ins->left];
                --ctx->depth; ctx->offset-={stride}; frame-={stride}; frame[{dst}]=result;'''
        elif op == 'BranchLoop':
            text = 'if(frame[ins->left]) goto loop; next=ctx->code+ins->right;'
        elif op == 'Back' and cached:
            text = '''if(!budget) EXIT(ABANDON,ins->site);
                --budget;
                if(ins->flags){if(!fuel) EXIT(FUEL,ins->site); --fuel;}
                next=ctx->code+ins->imm;'''
        elif cached and op == 'Rem_i32_Check' and 0 < constants.get(right, 0) <= 0x3fffffff:
            divisor = constants[right]
            text = f'''const i32 lhs=(i32)frame[ins->left];
                frame[ins->dst]=(u64)((u32)lhs<{2*divisor}U ? (lhs>={divisor} ? lhs-{divisor} : lhs) : lhs%{divisor});'''
        else:
            text = typed[op] if op in typed else inline[op]
            if op in ('Int', 'Copy', 'Equal'):
                text = f'if(!ins->flags) EXIT(HOST,ins->site);\n{text}'
        for field, value in zip(OPERANDS, values):
            text = text.replace('ins->'+field, f'{value}ULL' if field == 'imm' else f'{value}U')
        code.extend((text, '}'))
        if op == 'Int' and flags == 1:
            constants[dst] = imm
        else:
            for written in re.findall(r'frame\[(\d+)U(?:\+(1))?\]\s*=(?!=)', text):
                constants.pop(int(written[0])+int(written[1] or 0), None)
    if rows[-1][1] not in ('Jump', 'Branch', 'BranchLoop', 'Return', 'Back'):
        code.append(f'next=ctx->code+{end};')
    text = '\n'.join(code)
    if not cached:
        return text
    access = r'frame\[(\d+)U(?:\+(1))?\]'
    def slot(match):
        return int(match[1])+int(match[2] or 0)
    reads = {slot(match) for match in re.finditer(access, text)}
    writes = {slot(match) for match in re.finditer(access+r'\s*=(?!=)', text)}
    init = '\n'.join(f'u64 cell{index}=frame[{index}];' for index in sorted(reads))
    flush = ' '.join(f'frame[{index}]=cell{index};' for index in sorted(writes))
    text = re.sub(access, lambda match: f'cell{slot(match)}', text)
    text = re.sub(r'EXIT\(([^;]+)\);', lambda match: f'{{ {flush} EXIT({match[1]}); }}', text)
    return '\n'.join((init,text,flush))
