"""从共用清单生成 VM 处理段；不安全的跨区域操作只发宿主出口。"""
import sys
from pathlib import Path

from full import HERE, INLINE, OPS, numeric_source, source
from typed import typed_handlers
import re


def main(ir, out):
    _, report = source(ir.read_text())
    handlers = {name: INLINE[name] for name in ('Int', 'Copy', 'Less', 'Equal', 'Mark', 'Jump', 'Branch', 'Back')}
    handlers.update({
        'Charge': 'CHARGE_BUDGET(); CHARGE_FUEL();',
        'Add': '''i32 result;
            if (__builtin_add_overflow((i32)frame[ins->left],(i32)frame[ins->right],&result)) EXIT(OVERFLOW);
            STORE(result);''',
        'Add64': '''i64 result;
            if (__builtin_add_overflow((i64)frame[ins->left],(i64)frame[ins->right],&result)) EXIT(OVERFLOW);
            STORE(result);''',
    })
    typed = typed_handlers()
    typed['MixQuarterLoop'] = '''
            const MixQuarter *plan=ctx->mix_quarters+ins->imm;
            const Instruction *head=ins;
            i32 index=(i32)frame[plan->index];
            const i32 limit=(i32)frame[plan->limit];
            if(index<limit) {
                i32 value=(i32)frame[plan->value];
                i64 sum=(i64)frame[plan->sum], quarter;
                const i32 increment=(i32)frame[plan->increment];
                const i32 addend=(i32)frame[plan->addend];
                const i64 multiplier=plan->multiplier;
                const u32 shift=plan->shift;
                const i64 bias=((i64)1<<shift)-1;
                const i32 divisor=plan->divisor;
                const u32 metered=ctx->metered;
                do {
                    if(__builtin_mul_overflow(value,plan->multiply,&value)) { ins=head+2; EXIT(OVERFLOW); }
                    if(__builtin_add_overflow(value,addend,&value)) { ins=head+3; EXIT(OVERFLOW); }
                    const i64 quotient=((i64)value*multiplier+(bias & ((i64)value>>63)))>>shift;
                    value=(i32)((i64)value-quotient*divisor);
                    quarter=(i64)value*1073741824;
                    if(__builtin_add_overflow(sum,quarter,&sum)) { ins=head+7; EXIT(OVERFLOW); }
                    if(__builtin_add_overflow(index,increment,&index)) { ins=head+8; EXIT(OVERFLOW); }
                    ins=head+9;
                    CHARGE_BUDGET();
                    if(metered) CHARGE_FUEL();
                } while(index<limit);
                frame[plan->value]=(u64)value;
                frame[plan->sum]=(u64)sum;
                frame[plan->index]=(u64)index;
                STORE_AT(plan->quarter,quarter);
            }
            STORE_AT(plan->test,0);
            next=ctx->code+plan->exit;'''
    for name in ('Less', 'Equal'):
        compare = handlers[name].removeprefix('frame[ins->dst]=').removesuffix(';')
        typed[f'{name}Branch'] = f'const u64 test={compare}; STORE(test);' + '''
            ++ctx->steps;
            next=ctx->code+(test?next->imm:next->right);'''
    for name in ('Add', 'Add64', 'Add_i32_Check', 'Add_i64_Check', 'Add_fix'):
        typed[f'{name}Back'] = (handlers | typed)[name] + '''
            ins=next;
            ++ctx->steps;
            CHARGE();
            next=ctx->code+ins->imm;'''
    for bits in (8, 16, 32, 64):
        for sign in ('u', 'i'):
            ty = f'__{"INT" if sign == "i" else "UINT"}{bits}_TYPE__'
            for name, compare in zip(OPS[7:], ('==', '!=', '<', '<=', '>', '>='), strict=True):
                key = f'{name}_{sign}{bits}'
                expression = f'({ty})frame[ins->left] {compare} ({ty})frame[ins->right]'
                typed[key] = f'STORE({expression});'
                typed[key + '_Branch'] = f'const u64 test={expression}; STORE(test);' + '''
                    ++ctx->steps;
                    next=ctx->code+(test?next->imm:next->right);'''
    handlers.update(typed)
    bodies, table, constants = [], [], []
    base = len(report)
    report.extend({'name': name, 'opcode': base + index} for index, name in enumerate(typed))
    for row in report:
        name, opcode = row['name'], row['opcode']
        table.append(f'h_{name}' if name in handlers else 'h_host')
        if name not in handlers and name != 'Adjust':
            continue
        constants.append(f'pub(super) const {name.upper()}: u32 = {opcode};')
        if name == 'Adjust':
            continue
        statement = handlers[name]
        statement = re.sub(r'frame\[ins->dst\]=(.*?);', r'STORE(\1);', statement)
        if name == 'Copy':
            statement += ' ctx->copied+=8;'
        bodies.append(f'static CC unsigned h_{name}(ARGS) {{\n    ENTER();\n    {statement}\n    DISPATCH();\n}}')
    for name in (name for name in OPS if name not in ('Shl', 'Shr')):
        index = OPS.index(name)
        constant = 'ADD_ID' if name == 'Add' else name.upper()
        constants.append(f'pub(super) const {constant}: u64 = {index};')
    constants.append('pub(super) const INTEGER_ARITHMETIC: [[[[u32; 5]; 3]; 2]; 4] = [' + ','.join(
        '[' + ','.join('[' + ','.join('[' + ','.join(
            f'{op}_{sign}{bits}_{policy}'.upper() for op in OPS[:5]) + ']'
            for policy in ('Check', 'Sat', 'Wrap')) + ']' for sign in ('u', 'i')) + ']'
        for bits in (8, 16, 32, 64)) + '];')
    constants.append('pub(super) const FIX_ARITHMETIC: [u32; 5] = [' + ','.join(f'{op}_FIX'.upper() for op in OPS[:5]) + '];')
    constants.append('pub(super) const COMPARISON: [[[[u32; 2]; 6]; 2]; 4] = [' + ','.join(
        '[' + ','.join('[' + ','.join(
            f'[{op}_{sign}{bits},{op}_{sign}{bits}_Branch]'.upper() for op in OPS[7:]) + ']'
            for sign in ('u', 'i')) + ']' for bits in (8, 16, 32, 64)) + '];')
    text = (HERE / 'vm.c.in').read_text()
    declarations = '\n'.join(f'static Handler h_{name};' for name in handlers)
    arithmetic = numeric_source(integer_only=True).replace('unsigned lab_numeric(', 'static inline unsigned lab_numeric(')
    (out / 'portable.c').write_text(arithmetic + text.replace('DECLARATIONS', declarations).replace('TABLE', ','.join(table)).replace('HANDLERS', '\n'.join(bodies)))
    (out / 'portable_ops.rs').write_text('\n'.join(constants) + '\n')


if __name__ == '__main__':
    main(*map(Path, sys.argv[1:]))
