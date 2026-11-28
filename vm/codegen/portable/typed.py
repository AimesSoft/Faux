"""从 C34 同步数值段；只依赖已验证的帧字偏移。"""
from full import OPS


def integer_handler(op, bits, sign, policy):
    ty = f'__{"INT" if sign else "UINT"}{bits}_TYPE__'
    high = f'__{"INT" if sign else "UINT"}{bits}_MAX__'
    low = f'(-{high}-1)' if sign else '0'
    body = f'typedef {ty} Word;\nconst Word left=(Word)frame[ins->left], right=(Word)frame[ins->right];\nWord result;'
    if op in ('Add', 'Sub', 'Mul'):
        calc = f'__builtin_{op.lower()}_overflow(left,right,&result)'
        if policy == 'Check':
            body += f'\nif({calc}) EXIT(OVERFLOW);'
        elif policy == 'Wrap':
            body += f'\n(void){calc};'
        else:
            negative = {'Add': 'left<0', 'Sub': 'left<0', 'Mul': '(left<0)!=(right<0)'}[op] if sign else ('1' if op == 'Sub' else '0')
            body += f'\nif({calc}) result=({negative}) ? {low} : {high};'
    else:
        operator = '/' if op == 'Div' else '%'
        body += '\nif(!right) EXIT(DIVIDE_ZERO);'
        if sign:
            exceptional = 'result=0;' if op == 'Rem' else {
                'Check': 'EXIT(OVERFLOW);', 'Wrap': f'result={low};', 'Sat': f'result={high};',
            }[policy]
            body += f'\nif(left=={low} && right==-1) {{ {exceptional} }} else'
        body += f'\nresult=left {operator} right;'
    return body + '\nframe[ins->dst]=(u64)result;'


def typed_handlers():
    typed = {}
    for bits in (8, 16, 32, 64):
        for sign in (0, 1):
            for policy in ('Check', 'Sat', 'Wrap'):
                for op in OPS[:5]:
                    name = f'{op}_{"i" if sign else "u"}{bits}_{policy}'
                    typed[name] = integer_handler(op, bits, sign, policy)
    for op in ('Add', 'Sub', 'Rem'):
        typed[f'{op}_fix'] = integer_handler(op, 64, 1, 'Check')
    typed['Mul_fix'] = '''const wide result=((wide)(i64)frame[ins->left]*(i64)frame[ins->right])>>32;
        if(result!=(i64)result) EXIT(OVERFLOW);
        frame[ins->dst]=(u64)result;'''
    typed['Div_fix'] = '''const i64 left=(i64)frame[ins->left],right=(i64)frame[ins->right];
        if(!right) EXIT(DIVIDE_ZERO);
        if((u32)right==0) {
            const i64 divisor=right>>32;
            if(divisor==-1 && left==(-__INT64_MAX__-1)) EXIT(OVERFLOW);
            frame[ins->dst]=(u64)(left/divisor);
        } else {
            const wide result=((wide)left*0x100000000LL)/right;
            if(result!=(i64)result) EXIT(OVERFLOW);
            frame[ins->dst]=(u64)result;
        }'''
    typed['Convert_i32_fix'] = 'frame[ins->dst]=(u64)(u32)frame[ins->left]<<32;'
    typed['Convert_fix_i32'] = 'frame[ins->dst]=(u64)((i64)frame[ins->left]/0x100000000LL);'
    return typed
