"""从共用清单生成 VM 处理段；不安全的跨区域操作只发宿主出口。"""
import sys
from pathlib import Path

from full import HERE, INLINE, OPS, numeric_source, source


def main(ir, out):
    _, report = source(ir.read_text())
    handlers = {name: INLINE[name] for name in ('Int', 'Copy', 'Less', 'Equal', 'Mark', 'Jump', 'Branch', 'Back')}
    handlers.update({
        'Add': '''i32 result;
            if (__builtin_add_overflow((i32)frame[ins->left],(i32)frame[ins->right],&result)) EXIT(OVERFLOW);
            STORE(result);''',
        'Add64': '''i64 result;
            if (__builtin_add_overflow((i64)frame[ins->left],(i64)frame[ins->right],&result)) EXIT(OVERFLOW);
            STORE(result);''',
        'Numeric': '''u64 result;
            unsigned status=lab_numeric(ins->imm&255, (ins->imm>>8)&255, (ins->imm>>16)&1,
                ins->imm>>17, frame[ins->left], frame[ins->right], &result);
            if (status) EXIT(status);
            STORE(result);''',
        'Arithmetic32': '''i32 left=(i32)frame[ins->left], right=(i32)frame[ins->right], result;
            switch (ins->imm) {
            case SUB: if (__builtin_sub_overflow(left,right,&result)) EXIT(OVERFLOW); break;
            case MUL: if (__builtin_mul_overflow(left,right,&result)) EXIT(OVERFLOW); break;
            case DIV:
                if (!right) EXIT(DIVIDE_ZERO);
                if (left == (-2147483647-1) && right == -1) EXIT(OVERFLOW);
                result=left/right; break;
            case REM:
                if (!right) EXIT(DIVIDE_ZERO);
                result=right == -1 ? 0 : left%right; break;
            default: __builtin_unreachable();
            }
            STORE(result);''',
    })
    bodies, table, constants = [], [], []
    for row in report:
        name, opcode = row['name'], row['opcode']
        table.append(f'h_{name}' if name in handlers else 'h_host')
        if name not in handlers and name != 'Adjust':
            continue
        constants.append(f'pub(super) const {name.upper()}: u32 = {opcode};')
        if name == 'Adjust':
            continue
        statement = handlers[name]
        if statement.startswith('frame[ins->dst]='):
            statement = f'STORE({statement.removeprefix("frame[ins->dst]=").removesuffix(";")});'
        if name == 'Copy':
            statement += ' ctx->copied+=8;'
        bodies.append(f'static CC unsigned h_{name}(ARGS) {{\n    ENTER();\n    {statement}\n    DISPATCH();\n}}')
    for name in (name for name in OPS if name not in ('Shl', 'Shr')):
        index = OPS.index(name)
        constant = 'ADD_ID' if name == 'Add' else name.upper()
        constants.append(f'pub(super) const {constant}: u64 = {index};')
    text = (HERE / 'vm.c.in').read_text()
    text = text.replace('ARITHMETIC_CODES', ','.join(f'{name.upper()}={OPS.index(name)}' for name in ('Sub', 'Mul', 'Div', 'Rem')))
    declarations = '\n'.join(f'static Handler h_{name};' for name in handlers)
    arithmetic = numeric_source(integer_only=True).replace('unsigned lab_numeric(', 'static inline unsigned lab_numeric(')
    (out / 'portable.c').write_text(arithmetic + text.replace('DECLARATIONS', declarations).replace('TABLE', ','.join(table)).replace('HANDLERS', '\n'.join(bodies)))
    (out / 'portable_ops.rs').write_text('\n'.join(constants) + '\n')


if __name__ == '__main__':
    main(*map(Path, sys.argv[1:]))
