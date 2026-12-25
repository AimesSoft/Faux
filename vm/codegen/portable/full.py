"""生成固定操作集；按清单区分内联和必须交还宿主的操作。"""
import argparse
import json
from pathlib import Path
import re

HERE = Path(__file__).resolve().parent
HOST = {
    'Adjust Convert Builtin': 'numeric_host',
    'Charge GuardInout': 'transfer',
    'Snapshot Start Schedule Emit Events Spawn Destroy Attach DetachEntity Yield ExternCall': 'session',
    'OpenEntities AdvanceEntity OpenQuery AdvanceQuery OpenInputs AdvanceInput OpenFrozen AdvanceFrozen OpenArray AdvanceArray Open Row': 'cursor',
    'RegistryLookup PackRecord PackSum IsCase Local ReadOnlyLocal BorrowRead IntegerRepr TakeLocal Resource Component Field Case Index Key KeyPlace Read TryRead Write ProbeIndex ProbeComponent ProbeComponentPlace ProbePlace EntityComponent Put Remove Insert Erase Sort Clear Install Detach Const': 'storage',
}
INLINE = {
    'Int': 'frame[ins->dst]=ins->imm;',
    'Copy': 'frame[ins->dst]=frame[ins->left];',
    'Less': 'frame[ins->dst]=(i32)frame[ins->left] < (i32)frame[ins->right];',
    'Equal': 'frame[ins->dst]=(frame[ins->left] == frame[ins->right]) ^ ins->imm;',
    'Mark': '',
    'Jump': 'next=ctx->code+ins->imm;',
    'Branch': 'next=ctx->code+(frame[ins->left]?ins->imm:ins->right);',
    'Back': 'CHARGE(); next=ctx->code+ins->imm;',
    'ChargeNext': 'CHARGE_AT(1,ins->site+1);',
    'Call': 'TRANSFER();',
    'Next': 'TRANSFER();',
    'Return': '''if(!ins->flags) EXIT(HOST,ins->site);
        const u64 result=frame[ins->left];
        if(!ctx->depth){ctx->result=result; EXIT(DONE,ins->site);}
        const Link link=ctx->links[--ctx->depth];
        frame-=ctx->offset-link.offset;
        ctx->offset=link.offset;
        frame[link.dst]=result;
        next=ctx->code+link.resume;''',
    'Todo': 'EXIT(TODO,ins->site);',
    'Step': '''u64 result;
        unsigned status=lab_numeric(0,32,1,0,frame[ins->dst],frame[ins->left],&result);
        if(status) EXIT(status,ins->site);
        frame[ins->dst]=result;
        if(!budget) EXIT(ABANDON,ins->site+1);
        --budget;
        if(ins->flags){if(!fuel) EXIT(FUEL,ins->site+1); --fuel;}
        next=ctx->code+((i32)result<(i32)frame[ins->right]?ins->imm:ctx->pc+1);''',
    'FlatRead': 'const Slot view=ctx->slots[ins->left]; if(*view.stamp!=view.expected) EXIT(INVALID,ins->site); frame[ins->dst]=*view.word;',
    'FlatWrite': 'const Slot view=ctx->slots[ins->dst]; if(*view.stamp!=view.expected) EXIT(INVALID,ins->site); if(!*view.writable) EXIT(BACKUP,ins->site); *view.word=frame[ins->left];',
}
OPS = 'Add Sub Mul Div Rem Shl Shr Eq Ne Lt Le Gt Ge'.split()
NUMERIC = '''u64 result;
        unsigned status=lab_numeric(OPCODE,BITS,SIGNED,POLICY,frame[ins->left],frame[ins->right],&result);
        if(status) EXIT(status,ins->site);
        frame[ins->dst]=result;'''
INLINE['Add'] = NUMERIC.replace('OPCODE,BITS,SIGNED,POLICY', '0,32,1,CHECK')
INLINE['Add64'] = NUMERIC.replace('OPCODE,BITS,SIGNED,POLICY', '0,64,1,CHECK')
INLINE['Arithmetic32'] = NUMERIC.replace('OPCODE,BITS,SIGNED,POLICY', 'ins->imm,32,1,CHECK')
INLINE['Numeric'] = NUMERIC.replace('OPCODE,BITS,SIGNED,POLICY', 'ins->imm,ins->bits,ins->sign,ins->flags')


def numeric_source(integer_only=False):
    operators = dict(zip(OPS, '+ - * / % << >> == != < <= > >='.split()))
    bodies = []
    for index, op in enumerate(OPS):
        operator = operators[op]
        floating = f'return finish_float(left_f {operator} right_f,bits,out);'
        if op == 'Rem':
            floating = 'return finish_float(__builtin_fmod(left_f,right_f),bits,out);'
        if op in ('Shl', 'Shr'):
            floating = 'return HOST;'
        expression = f'exact=left {operator} right; wrapped=(uwide)exact;'
        if op == 'Mul':
            expression = '''
                if (policy==FIX) exact=(left*right)>>32;
                else valid=!__builtin_mul_overflow(left,right,&exact);
                wrapped=(uwide)left*(uwide)right;'''
        elif op == 'Div':
            expression = 'if(!right) return DIVIDE_ZERO; exact=(policy==FIX?left*((wide)1<<32):left)/right; wrapped=(uwide)exact;'
        elif op == 'Rem':
            expression = 'if(!right) return DIVIDE_ZERO; ' + expression
        elif op == 'Shl':
            expression = '''
                wrapped=(uwide)left<<((u32)right&127);
                valid=right>=0 && right<128 && ((wide)wrapped>>(unsigned)right)==left;
                exact=(wide)wrapped;'''
        elif op == 'Shr':
            expression = 'exact=left>>(unsigned)(right<0?0:right>127?127:right); wrapped=(uwide)exact;'
        if index >= OPS.index('Eq'):
            floating = f'*out=left_f {operator} right_f; return OK;'
            expression = f'*out=left {operator} right; return OK;'
        else:
            expression += '\nreturn finish(exact,valid,wrapped,bits,sign,policy,out);'
        float_case = '' if integer_only else f'if (policy == FLOAT) {{\nconst double left_f=decode_float(first,bits),right_f=decode_float(second,bits);\n{floating}\n}}'
        bodies.append(f'case {index}: {{\n{float_case}\n{expression}\n}}')
    template = (HERE/'numeric.c.in').read_text()
    if integer_only:
        template = template.split('static double decode_float', 1)[0]
    return template + '''
unsigned lab_numeric(unsigned op, unsigned bits, unsigned sign, unsigned policy, u64 first, u64 second, u64 *out) {
    const wide left=extend(first,bits,sign), right=extend(second,bits,sign);
    wide exact=0; uwide wrapped=0; unsigned valid=1;
    switch(op) {
''' + '\n'.join(bodies) + '\n}\n__builtin_unreachable();\n}\n'


def source(ir):
    section = ir.split('pub enum Op {', 1)[1].split('\n}', 1)[0]
    declared = re.findall(r'^    ([A-Z]\w*)(?=\(|\s*[{,])', section, re.M)
    hosts = {name: route for names, route in HOST.items() for name in names.split()}
    ops = declared + ['Step', 'FlatRead', 'FlatWrite']
    if not declared or set(ops) != set(hosts) | set(INLINE) or len(ops) != len(set(ops)):
        raise ValueError(f'操作清单与执行形不匹配：{set(ops) ^ (set(hosts) | set(INLINE))}')
    bodies, report = [], []
    for opcode, name in enumerate(ops):
        route = hosts.get(name, 'inline')
        statement = INLINE.get(name, 'EXIT(HOST,ins->site);')
        if name in ('Copy', 'Equal', 'Int'):
            statement = f'if(!ins->flags) EXIT(HOST,ins->site);\n{statement}'
            route = 'verified_word_or_host'
        if name in ('Call', 'Next'):
            route = 'verified_transfer_or_host'
        if name == 'Return':
            route = 'verified_word_or_host'
        if name == 'Arithmetic32':
            statement = statement.replace('unsigned status=lab_numeric',
                'if(ins->imm==4 && (i32)frame[ins->left]==(-2147483647-1) && (i32)frame[ins->right]==-1){frame[ins->dst]=0; DISPATCH();}\n        unsigned status=lab_numeric')
        terminal = name in hosts or name in ('Call', 'Next', 'Todo')
        bodies.append(f'static CC unsigned h_{name}(ARGS) {{\n' + ('' if name in hosts or name == 'Todo' else 'ENTER();\n') + f'{statement}\n' + ('' if terminal else 'DISPATCH();\n') + '}')
        report.append(dict(opcode=opcode, name=name, route=route))
    template = (HERE/'full.c.in').read_text()
    return numeric_source()+template.replace('DECLARATIONS', '\n'.join(f'static Handler h_{name};' for name in ops)).replace('TABLE', ','.join(f'h_{name}' for name in ops)).replace('HANDLERS', '\n'.join(bodies)), report


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('ir', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    code, report = source(args.ir.read_text())
    args.output.write_text(code)
    args.output.with_suffix('.json').write_text(json.dumps(report, ensure_ascii=False, indent=2)+'\n')
