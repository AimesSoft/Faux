"""生成固定操作集；按清单区分内联和必须交还宿主的操作。"""
import argparse
import json
from pathlib import Path
import re

HERE = Path(__file__).resolve().parent
SLOT_READ = 'frame[ins->dst]=*view->word;'
SLOT_WRITE = 'if(!*view->writable) EXIT(BACKUP,ins->site);\n        *view->word=frame[ins->left];'
HOST = {
    'Adjust Builtin': 'numeric_host',
    'Snapshot Start Schedule Emit Events Spawn Destroy Attach DetachEntity ExternCall': 'session',
    'OpenEntities AdvanceEntity OpenQuery AdvanceQuery Open Row': 'cursor',
    'RegistryLookup PackRecord PackSum IsCase Local ReadOnlyLocal BorrowRead IntegerRepr TakeLocal Resource Component Case Key KeyPlace TryRead ProbeIndex ProbeComponent ProbeComponentPlace ProbePlace EntityComponent Put Remove Insert Erase Sort Clear Install Detach Const': 'storage',
}
INLINE = {
    'Int': 'frame[ins->dst]=ins->imm;',
    'Copy': 'frame[ins->dst]=frame[ins->left];',
    'Less': 'frame[ins->dst]=(i32)frame[ins->left] < (i32)frame[ins->right];',
    'Equal': 'frame[ins->dst]=(frame[ins->left] == frame[ins->right]) ^ ins->imm;',
    'Mark': '',
    'Jump': 'next=ctx->code+ins->imm;',
    'Branch': 'next=ctx->code+(frame[ins->left]?ins->imm:ins->right);',
    'Back': 'CHARGE_AT(ins->flags,ins->site); next=ctx->code+ins->imm;',
    'Charge': 'CHARGE_AT(1,ins->site);',
    'ChargeNext': 'CHARGE_AT(1,ins->site+1);',
    'GuardInout': '''if(!(ins->flags&2)) EXIT(HOST,ins->site);
        if(!disjoint(ctx,frame,ins->right)) EXIT(OVERLAP,ins->site);
        if(ins->flags&1) CHARGE_AT(1,ins->site+1);''',
    'Call': 'TRANSFER_OP(ins->flags,ins->right,ins->left,ins->imm,ins->dst);',
    'Next': 'TRANSFER_OP(ins->flags,ins->right,ins->left,ins->imm,ins->dst);',
    'Return': '''if(!ins->flags) EXIT(HOST,ins->site);
        const u64 result=frame[ins->left];
        if(!ctx->depth){ctx->result=result; EXIT(DONE,ins->site);}
        const Link link=ctx->links[--ctx->depth];
        frame-=ctx->offset-link.offset;
        ctx->offset=link.offset;
        frame[link.dst]=result;
        next=ctx->code+link.resume;''',
    'Todo': 'EXIT(TODO,ins->site);',
    'Yield': 'EXIT(SUSPENDED,ins->site);',
    'OpenFrozen': 'if(!ins->flags) EXIT(HOST,ins->site); frame[ins->dst]=ins->imm; frame[ins->dst+1]=0;',
    'AdvanceFrozen': '''if(!ins->flags) EXIT(HOST,ins->site);
        const WordRows rows=ctx->rows[frame[ins->left]];
        const u64 position=frame[ins->left+1];
        if(position==rows.count) next=ctx->code+ins->imm;
        else {
            if(ins->flags&2) frame[ins->dst]=rows.words[position];
            frame[ins->left+1]=position+1;
        }''',
    'Step': '''i32 result;
        if(__builtin_add_overflow((i32)frame[ins->dst],(i32)frame[ins->left],&result)) EXIT(OVERFLOW,ins->site);
        frame[ins->dst]=(u64)result;
        if(!budget) EXIT(ABANDON,ins->site+1);
        --budget;
        if(ins->flags){if(!fuel) EXIT(FUEL,ins->site+1); --fuel;}
        if((i32)result<(i32)frame[ins->right]) next=ctx->code+ins->imm;''',
    'Convert': '''u64 result;
        unsigned status=convert(frame[ins->left],ins->right,ins->bits,ins->sign,ins->flags,&result);
        if(status) EXIT(status,ins->site);
        frame[ins->dst]=result;''',
    'FlatRead': 'const Slot view=ctx->slots[ins->left]; if(*view.stamp!=view.expected) EXIT(INVALID,ins->site); frame[ins->dst]=*view.word;',
    'FlatWrite': 'const Slot view=ctx->slots[ins->dst]; if(*view.stamp!=view.expected) EXIT(INVALID,ins->site); if(!*view.writable) EXIT(BACKUP,ins->site); *view.word=frame[ins->left];',
    'Index': '''if(!ins->flags) EXIT(HOST,ins->site);
        const PageView page=ctx->pages[ins->imm];
        const u32 index=(u32)frame[ins->right];
        if(index>=page.count) EXIT(INVALID,ins->site);
        const u32 slot=page.first+index*page.stride;
        const u64 stamp=*ctx->slots[slot].stamp;
        if(!stamp) EXIT(INVALID,ins->site);
        frame[ins->dst]=slot; frame[ins->dst+1]=stamp;''',
    'OpenArray': '''if(!ins->flags) EXIT(HOST,ins->site);
        frame[ins->dst]=ins->imm; frame[ins->dst+1]=0;''',
    'AdvanceArray': '''if(!ins->flags) EXIT(HOST,ins->site);
        const PageView page=ctx->pages[frame[ins->left]];
        const u64 position=frame[ins->left+1];
        if(position>=page.count) next=ctx->code+ins->imm;
        else {
            if(position>2147483647) EXIT(OVERFLOW,ins->site);
            const u32 slot=page.first+(u32)position*page.stride;
            const u64 stamp=*ctx->slots[slot].stamp;
            if(!stamp) EXIT(INVALID,ins->site);
            frame[ins->left+1]=position+1;
            frame[ins->dst]=slot; frame[ins->dst+1]=stamp;
        }''',
    'Field': '''if(!ins->flags) EXIT(HOST,ins->site);
        const u64 slot=frame[ins->left], stamp=frame[ins->left+1];
        if(*ctx->slots[slot].stamp!=stamp) EXIT(INVALID,ins->site);
        frame[ins->dst]=slot+ins->imm; frame[ins->dst+1]=stamp;''',
    'Read': '''if(!ins->flags) EXIT(HOST,ins->site);
        const Slot *view=ctx->slots+frame[ins->left];
        if(*view->stamp!=frame[ins->left+1]) EXIT(INVALID,ins->site);
        ''' + SLOT_READ,
    'Write': '''if(!ins->flags) EXIT(HOST,ins->site);
        const Slot *view=ctx->slots+frame[ins->dst];
        if(*view->stamp!=frame[ins->dst+1]) EXIT(INVALID,ins->site);
        ''' + SLOT_WRITE,
}
OPS = 'Add Sub Mul Div Rem Shl Shr Eq Ne Lt Le Gt Ge'.split()
INLINE['OpenInputs'] = INLINE['OpenFrozen']
INLINE['AdvanceInput'] = INLINE['AdvanceFrozen']
NUMERIC = '''u64 result;
        unsigned status=lab_numeric(OPCODE,BITS,SIGNED,POLICY,frame[ins->left],frame[ins->right],&result);
        if(status) EXIT(status,ins->site);
        frame[ins->dst]=result;'''
INLINE['Arithmetic32'] = NUMERIC.replace('OPCODE,BITS,SIGNED,POLICY', 'ins->imm,32,1,CHECK')
INLINE['Numeric'] = NUMERIC.replace('OPCODE,BITS,SIGNED,POLICY', 'ins->imm,ins->bits,ins->sign,ins->flags')


def integer_handler(op, bits, sign, policy):
    ty = f'__{"INT" if sign else "UINT"}{bits}_TYPE__'
    high = f'__{"INT" if sign else "UINT"}{bits}_MAX__'
    low = f'(-{high}-1)' if sign else '0'
    body = f'typedef {ty} Word;\nconst Word left=(Word)frame[ins->left], right=(Word)frame[ins->right];\nWord result;'
    if op in ('Add', 'Sub', 'Mul'):
        calc = f'__builtin_{op.lower()}_overflow(left,right,&result)'
        if policy == 'Check':
            body += f'\nif({calc}) EXIT(OVERFLOW,ins->site);'
        elif policy == 'Wrap':
            body += f'\n(void){calc};'
        else:
            negative = {'Add': 'left<0', 'Sub': 'left<0', 'Mul': '(left<0)!=(right<0)'}[op] if sign else ('1' if op == 'Sub' else '0')
            body += f'\nif({calc}) result=({negative}) ? {low} : {high};'
    else:
        operator = '/' if op == 'Div' else '%'
        body += '\nif(!right) EXIT(DIVIDE_ZERO,ins->site);'
        if sign:
            exceptional = 'result=0;' if op == 'Rem' else {
                'Check': 'EXIT(OVERFLOW,ins->site);', 'Wrap': f'result={low};', 'Sat': f'result={high};',
            }[policy]
            body += f'\nif(left=={low} && right==-1) {{ {exceptional} }} else'
        body += f'\nresult=left {operator} right;'
    return body + '\nframe[ins->dst]=(u64)result;'


def scalar_type(bits, sign):
    return f'__{"INT" if sign else "UINT"}{bits}_TYPE__'


def integer_shift(op, bits, sign, policy, unsigned_count):
    word = scalar_type(bits, sign)
    count_word = 'u64' if unsigned_count else 'i64'
    nonnegative = 'right' if unsigned_count else '(right<0 ? 0 : right)'
    body = f'''typedef {word} Word;
        const Word left=(Word)frame[ins->left];
        const {count_word} right=({count_word})frame[ins->right];'''
    if op == 'Shr':
        shift = f'left>>({nonnegative}>={bits} ? {bits-1} : {nonnegative})' if sign else f'{nonnegative}>={bits} ? 0 : left>>{nonnegative}'
        return body + f'\nframe[ins->dst]=(u64)({shift});'
    if policy == 'Wrap':
        return body + f'\nconst unsigned count=(u64)right&127; frame[ins->dst]=count>={bits} ? 0 : (u64)(Word)((u64)left<<count);'
    limit = f'__{"INT" if sign else "UINT"}{bits}_MAX__'
    fault = 'EXIT(OVERFLOW,ins->site);'
    if policy == 'Check':
        return body + f'''
        if((u64)right>=128 || ((u64)right>={bits} && left)) {{ {fault} }}
        const Word result=(u64)right>={bits} ? 0 : (Word)((u64)left<<right);
        if((u64)right<{bits} && (result>>right)!=left) {{ {fault} }}
        frame[ins->dst]=(u64)result;'''
    # 裁判在数学结果不适合 i128 时饱和到上界，即使左数为负。
    return body + f'''
        if((u64)right>=128) frame[ins->dst]={limit};
        else {{
            const wide exact=(wide)((uwide)(wide)left<<right);
            u64 result;
            finish(exact,(exact>>right)==(wide)left,0,{bits},{sign},SATURATE,&result);
            frame[ins->dst]=result;
        }}'''


def conversion_handler(source, target, policy):
    src, src_bits, src_sign, src_kind = source
    dst, dst_bits, dst_sign, dst_kind = target
    raw = 'frame[ins->left]'
    if src_kind == 'FLOAT':
        value = f'decode_float({raw},{src_bits})'
    else:
        value = f'({scalar_type(src_bits, src_sign)}){raw}'
    if dst_kind == 'FIX':
        if src_kind == 'FIX':
            return f'frame[ins->dst]={raw};'
        if src_kind == 'FLOAT':
            return f'frame[ins->dst]=float_to_fix({value});'
        guard = ''
        if src_bits > 32 or (src_bits == 32 and not src_sign):
            low = 'value < (-__INT32_MAX__-1) || ' if src_sign else ''
            guard = f'if({low}value > __INT32_MAX__) EXIT(OVERFLOW,ins->site);'
        return f'const {scalar_type(src_bits, src_sign)} value={value}; {guard} frame[ins->dst]=(u64)(u32)value<<32;'
    if dst_kind == 'FLOAT':
        if src_kind == 'FIX':
            value = f'(double)({value})/0x1p32'
        if dst_bits == 32 and src_kind == 'INT':
            return f'frame[ins->dst]=((union {{float value; u32 raw;}}){{.value=(float)({value})}}).raw;'
        return f'''u64 result;
        if(finish_float({value},{dst_bits},&result)) EXIT(HOST,ins->site);
        frame[ins->dst]=result;'''
    if src_kind == 'FIX':
        value += '/0x100000000LL'
    if src_kind == 'FLOAT':
        return f'''const wide whole=float_whole({value});
        u64 result;
        if(finish(whole,1,(uwide)whole,{dst_bits},{dst_sign},{policy},&result)) EXIT(OVERFLOW,ins->site);
        frame[ins->dst]=result;'''
    word = scalar_type(dst_bits, dst_sign)
    if policy == 'WRAP':
        return f'frame[ins->dst]=(u64)({word})({value});'
    high = f'__{"INT" if dst_sign else "UINT"}{dst_bits}_MAX__'
    low = f'(-{high}-1)' if dst_sign else '0'
    overflow = 'EXIT(OVERFLOW,ins->site);' if policy == 'CHECK' else f'result=value<0 ? {low} : {high};'
    return f'''const {scalar_type(src_bits, src_sign)} value={value};
        {word} result;
        if(__builtin_add_overflow(value,0,&result)) {{ {overflow} }}
        frame[ins->dst]=(u64)result;'''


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
    mul_fix = 'const wide result=((wide)(i64)frame[ins->left]*(i64)frame[ins->right])>>32;'
    div_fix = '''const i64 left=(i64)frame[ins->left],right=(i64)frame[ins->right];
        if(!right) EXIT(DIVIDE_ZERO,ins->site);
        if((u32)right==0) {
            const i64 divisor=right>>32;
            DIVIDE_WORD
        } else {
            const wide result=((wide)left*0x100000000LL)/right;NARROW
        }'''
    check_fix = '\n        if(result!=(i64)result) EXIT(OVERFLOW,ins->site);'
    store_fix = '\n        frame[ins->dst]=(u64)result;'
    typed['Mul_fix'] = mul_fix + check_fix + store_fix
    typed['Div_fix'] = div_fix.replace('DIVIDE_WORD', '''if(divisor==-1 && left==(-__INT64_MAX__-1)) EXIT(OVERFLOW,ins->site);
            frame[ins->dst]=(u64)(left/divisor);''').replace('NARROW', check_fix + store_fix)
    typed['Convert_i32_fix'] = 'frame[ins->dst]=(u64)(u32)frame[ins->left]<<32;'
    typed['Convert_fix_i32'] = 'frame[ins->dst]=(u64)((i64)frame[ins->left]/0x100000000LL);'
    integers = [(f'{"i" if sign else "u"}{bits}',bits,sign,'INT') for bits in (8,16,32,64) for sign in (0,1)]
    scalars = integers + [('fix',64,1,'FIX'), ('f32',32,0,'FLOAT'), ('f64',64,0,'FLOAT')]
    comparisons = dict(zip(OPS[7:], ('==', '!=', '<', '<=', '>', '>=')))
    for tag, bits, sign, kind in scalars:
        word = scalar_type(bits, sign)
        decode = (lambda arg: f'decode_float(frame[ins->{arg}],{bits})') if kind == 'FLOAT' else (lambda arg: f'({word})frame[ins->{arg}]')
        left, right = decode('left'), decode('right')
        for op, operator in comparisons.items():
            typed[f'{op}_{tag}'] = f'frame[ins->dst]={left} {operator} {right};'
        if kind == 'INT':
            for policy in ('Check', 'Sat', 'Wrap'):
                for op in ('Shl','Shr'):
                    typed[f'{op}_{tag}_{policy}'] = integer_shift(op,bits,sign,policy,False)
                    typed[f'{op}_{tag}_{policy}_U64Count'] = integer_shift(op,bits,sign,policy,True)
        if kind == 'FLOAT':
            for op, operator in zip(OPS[:5], ('+', '-', '*', '/', '%')):
                expr = f'__builtin_fmod({left},{right})' if operator == '%' else f'{left} {operator} {right}'
                typed[f'{op}_{tag}'] = f'''u64 result;
        if(finish_float({expr},{bits},&result)) EXIT(HOST,ins->site);
        frame[ins->dst]=result;'''
    for source in scalars:
        for target in scalars:
            policies = ('Check', 'Sat', 'Wrap') if target[3] == 'INT' else ('',)
            for policy in policies:
                name = f'Convert_{source[0]}_{target[0]}'
                if policy:
                    name += '_' + policy
                typed.setdefault(name, conversion_handler(source,target,{'Check':'CHECK','Sat':'SATURATE','Wrap':'WRAP','':''}[policy]))
    typed['Mul_fix_Wrap'] = mul_fix + store_fix
    typed['Div_fix_Wrap'] = div_fix.replace('DIVIDE_WORD',
        'frame[ins->dst]=divisor==-1 ? 0ULL-(u64)left : (u64)(left/divisor);').replace('NARROW', store_fix)
    return typed


INLINE['Add'] = integer_handler('Add', 32, 1, 'Check')
INLINE['Add64'] = integer_handler('Add', 64, 1, 'Check')

STABLE = {
    'StableField': 'frame[ins->dst]=frame[ins->left]+ins->imm; frame[ins->dst+1]=1;',
    'StableRead': 'frame[ins->dst]=ctx->slots[0].word[frame[ins->left]];',
    'StableWrite': 'ctx->slots[0].word[frame[ins->dst]]=frame[ins->left];',
}

LINKED_STORAGE = {
    'LocalWord': 'frame[ins->dst]=frame[ins->left];',
    'ReadLocalWord': 'frame[ins->dst]=frame[ins->left];',
    'WriteLocalWord': 'frame[ins->dst]=frame[ins->left];',
    'ResourceSlot': '''const Slot *view=ctx->slots+ins->imm;
        frame[ins->dst]=ins->imm; frame[ins->dst+1]=view->expected;''',
}

PROVEN_HANDLERS = {
    'ReadValid': 'const Slot *view=ctx->slots+frame[ins->left];\n        ' + SLOT_READ,
    'WriteValid': 'const Slot *view=ctx->slots+frame[ins->dst];\n        ' + SLOT_WRITE,
    # 先比较强制与已归属的燃料；剩余量比较也会拒绝两类燃料相加溢出的输入。
    'MeterGuard': '''const u64 owned=frame[ins->right];
        frame[ins->dst]=budget>=frame[ins->left] && fuel>=owned
            && (!ins->flags || fuel-owned>=frame[ins->bits]);''',
    'ChargeUnchecked': 'budget-=ins->imm; if(ins->flags) fuel-=ins->imm;',
}


def proven_selections(typed):
    # 清单记录已核实的事实允许替换哪个段。同一回绕段仍可用来执行回绕类型。
    selections = {
        name.replace('_Check', '_Wrap'): ('no_overflow', [name])
        for name in typed if name.split('_', 1)[0] in OPS[:7] and '_Check' in name
    }
    selections['Add_i32_Wrap'][1].append('Add')
    selections['Add_i64_Wrap'][1].extend(('Add64', 'Add_fix'))
    selections['Sub_i64_Wrap'][1].append('Sub_fix')
    selections['Rem_i64_Wrap'][1].append('Rem_fix')
    selections.update({
        'Mul_fix_Wrap': ('no_overflow', ['Mul_fix']),
        'Div_fix_Wrap': ('no_overflow', ['Div_fix']),
        'LocalWord': ('local_no_escape', ['Local', 'ReadOnlyLocal']),
        'ReadLocalWord': ('local_no_escape', ['Read']),
        'WriteLocalWord': ('local_no_escape', ['Write']),
        'ReadValid': ('place_valid', ['Read']),
        'WriteValid': ('place_valid', ['Write']),
        'LibraryRegionReadValid': ('place_valid', ['LibraryRegionRead']),
        'LibraryRegionWriteValid': ('place_valid', ['LibraryRegionWrite']),
        'ChargeUnchecked': ('meter_covered', ['Charge', 'ChargeNext']),
    })
    return selections


BORROWED_SPAN = {
    'SpanRead': 'frame[ins->dst]=ctx->slots[0].word[ins->imm];',
    'SpanWrite': 'ctx->slots[0].word[ins->imm]=frame[ins->left];',
    'SpanEnd': 'EXIT(SPAN_END,ins->site);',
}
REGION_PAGE = {
    'RegionRead': '''const u32 root=ins->left;
        if(n3_region_load(ctx->region,ins->imm,region_root(frame+root),frame+ins->dst)!=N3_OK) EXIT(INVALID,ins->site);''',
    'RegionWrite': '''const u32 root=ins->dst;
        if(n3_region_store(ctx->region,ins->imm,region_root(frame+root),frame[ins->left])!=N3_OK) EXIT(INVALID,ins->site);''',
    'ArrayRegionRead': '''const ArrayRegion *page=ctx->region;
        const u64 *place=frame+ins->left;
        const u64 row=place[0]-page->first;
        if(!array_live(page,place,row)) EXIT(INVALID,ins->site);
        frame[ins->dst]=page->words[row*page->width+ins->imm];''',
    'ArrayRegionWrite': '''const ArrayRegion *page=ctx->region;
        const u64 *place=frame+ins->dst;
        const u64 row=place[0]-page->first;
        if(!array_live(page,place,row)) EXIT(INVALID,ins->site);
        if(!page->writable) EXIT(BACKUP,ins->site);
        page->words[row*page->width+ins->imm]=frame[ins->left];''',
    'ArrayRegionIndex': '''const ArrayRegion *page=ctx->region;
        const u64 index=(u64)(i64)(i32)frame[ins->right];
        if(index>=page->length) EXIT(OUT_OF_BOUNDS,ins->site);
        const u64 row=index-page->first;
        if(row>=page->count) EXIT(ARRAY_PAGE,ins->site);
        array_capture(frame+ins->dst,page,index,row);''',
    'ArrayRegionAdvance': '''const ArrayRegion *page=ctx->region;
        const u64 index=frame[ins->left];
        if(index>=page->length) next=ctx->code+ins->imm;
        else {
            const u64 row=index-page->first;
            if(row>=page->count) EXIT(ARRAY_PAGE,ins->site);
            array_capture(frame+ins->dst,page,index,row);
            frame[ins->left]=index+1;
        }''',
}
LINKED_QUERY = {
    'QueryOpen': 'EXIT(QUERY_OPEN,ins->site);',
    'QueryAdvance': 'EXIT(QUERY_ADVANCE,ins->site);',
}
LINKED_EVENTS = {
    'EventEmit': 'EXIT(EVENT_EMIT,ins->site);',
    'EventRead': 'EXIT(EVENT_READ,ins->site);',
}
LINKED_PLACES = ('PlaceIndex', 'PlaceField', 'PlaceRead', 'PlaceWrite', 'PlaceOpenArray', 'PlaceAdvanceArray')


def numeric_source():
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
        bodies.append(f'case {index}: {{\nif (policy == FLOAT) {{\nconst double left_f=decode_float(first,bits),right_f=decode_float(second,bits);\n{floating}\n}}\n{expression}\n}}')
    return (HERE/'numeric.c.in').read_text() + '''
unsigned lab_numeric(unsigned op, unsigned bits, unsigned sign, unsigned policy, u64 first, u64 second, u64 *out) {
    const wide left=extend(first,bits,sign&1);
    const wide right=(op==5 || op==6) ? (sign&2 ? (wide)second : (wide)(i64)second) : extend(second,bits,sign);
    sign&=1;
    wide exact=0; uwide wrapped=0; unsigned valid=1;
    switch(op) {
''' + '\n'.join(bodies) + '\n}\n__builtin_unreachable();\n}\n'


def library_builtins():
    handlers = {
        'LibraryFloor_fix': 'frame[ins->dst]=frame[ins->left]&~0xffffffffULL;',
        'LibrarySinTurns_fix': 'frame[ins->dst]=sin_turns_word(frame[ins->left]);',
        'LibraryCosTurns_fix': 'frame[ins->dst]=sin_turns_word(frame[ins->left]+(1ULL<<30));',
    }
    for tag, bits, signed in [('fix', 64, True)] + [
        (f'{prefix}{bits}', bits, signed) for prefix, signed in [('i', True), ('u', False)]
        for bits in (8, 16, 32, 64)
    ]:
        word = scalar_type(bits, signed)
        for name, pick in [('Min', 'left>right ? right : left'), ('Max', 'left>right ? left : right'),
                           ('Clamp', 'lower>high ? high : lower')]:
            body = f'const {word} left=({word})frame[ins->left], right=({word})frame[ins->right];'
            if name == 'Clamp':
                body += f'\nconst {word} lower=left>right ? left : right, high=({word})frame[ins->bits];'
            handlers[f'Library{name}_{tag}'] = body + f'\nframe[ins->dst]=(u64)({pick});'
        if not signed:
            handlers[f'LibraryAbs_{tag}'] = f'frame[ins->dst]=(u64)({word})frame[ins->left];'
            continue
        maximum = f'__INT{bits}_MAX__'
        for policy in ('Check', 'Sat', 'Wrap') if tag != 'fix' else ('',):
            body = f'const {word} value=({word})frame[ins->left];'
            if policy == 'Wrap':
                body += f'\nframe[ins->dst]=value<0 ? (u64)({word})(0ULL-(u64)value) : (u64)value;'
            else:
                if policy == 'Sat':
                    body += f'\nframe[ins->dst]=(u64)(value==(-{maximum}-1) ? {maximum} : value<0 ? -value : value);'
                else:
                    body += f'\nif(value==(-{maximum}-1)) EXIT(OVERFLOW,ins->site);\nframe[ins->dst]=(u64)(value<0 ? -value : value);'
            handlers[f'LibraryAbs_{tag}' + (f'_{policy}' if policy else '')] = body
    for tag, bits in [('f32', 32), ('f64', 64)]:
        handlers[f'LibraryAbs_{tag}'] = ('const u32 magnitude=(u32)frame[ins->left]&0x7fffffffU;\n'
            'if(magnitude>0x7f800000U && magnitude<0x7fc00000U) EXIT(FLOAT_BITS,ins->site);\n'
            'frame[ins->dst]=magnitude;' if bits == 32 else 'frame[ins->dst]=frame[ins->left]&0x7fffffffffffffffULL;')
        for name, pick in [('Min', 'greater ? right : left'), ('Max', 'greater ? left : right')]:
            handlers[f'Library{name}_{tag}'] = f'''const u64 left=frame[ins->left], right=frame[ins->right];
                const unsigned greater=float_order_key(left,{bits})>float_order_key(right,{bits});
                frame[ins->dst]={pick};'''
        handlers[f'LibraryClamp_{tag}'] = f'''const u64 left=frame[ins->left], right=frame[ins->right], high=frame[ins->bits];
            const u64 left_key=float_order_key(left,{bits}), right_key=float_order_key(right,{bits});
            const unsigned greater=left_key>right_key;
            const u64 lower=greater ? left : right, lower_key=greater ? left_key : right_key;
            frame[ins->dst]=lower_key>float_order_key(high,{bits}) ? high : lower;'''
    return handlers


LIBRARY = {
    'LibraryBackLess': '''CHARGE_AT(ins->flags,ins->site);
        const Instruction *less=ctx->code+ins->imm, *branch=less+1;
        const u64 test=(i32)frame[less->left] < (i32)frame[less->right];
        frame[less->dst]=test;
        next=ctx->code+(test?branch->imm:branch->right);''',
    'LibraryCallWord': '''CHARGE_AT(ins->flags,ins->site+1);
        const u32 stride=ins->left;
        frame[stride+ins->bits]=frame[ins->right];
        ctx->links[ctx->depth++]=(Link){ctx->offset,(u32)(ins-ctx->code)+1,ins->dst};
        ctx->offset+=stride; frame+=stride;
        next=ctx->code+ins->imm;''',
    'LibraryTailWord': '''CHARGE_AT(ins->flags,ins->site+1);
        frame[ins->bits]=frame[ins->right];
        next=ctx->code+ins->imm;''',
    'LibraryTailSameMetered': '''CHARGE_AT(1,ins->site+1);
        next=(const Instruction *)ins->imm;''',
    'LibraryDivFixPow2': '''const i64 value=(i64)frame[ins->left];
        const i64 round=(value>>63)&((1LL<<ins->bits)-1);
        frame[ins->dst]=(u64)((value+round)>>ins->bits);''',
    'LibraryIndexStatic': '''const u32 index=(u32)frame[ins->right];
        if(index>=frame[ins->left]) EXIT(OUT_OF_BOUNDS,ins->site);
        frame[ins->dst]=(u64)ins->left+1+index;''',
    'LibraryRemPositive': '''const i32 value=(i32)frame[ins->left];
        const u32 divisor=(u32)ins->imm, magnitude=value<0 ? 0U-(u32)value : (u32)value;
        const u32 quotient=((u64)magnitude*ins->bits)>>32;
        const u32 residue=magnitude-quotient*divisor;
        const i32 result=(i32)(residue>=divisor ? residue-divisor : residue);
        frame[ins->dst]=(u64)(value<0 ? -result : result);''',
    'LibraryHost': 'EXIT(HOST,ins->site);',
    'LibraryReturnWords': '''const u64 *source=frame+ins->left;
        if(!ctx->depth){ctx->result=ctx->offset+ins->left; EXIT(DONE,ins->site);}
        const Link link=ctx->links[--ctx->depth];
        frame-=ctx->offset-link.offset;
        ctx->offset=link.offset;
        for(u32 word=0;word<ins->bits;++word) frame[link.dst+word]=source[word];
        next=ctx->code+link.resume;''',
    'LibraryOpenFrozen': 'frame[ins->dst]=ins->imm; frame[ins->dst+1]=0;',
    'LibraryRegistryLookup': '''const u64 *pool=(const u64 *)ctx->rows+ins->imm;
        const u64 stride=(u64)ins->bits+1, key=frame[ins->left];
        const u64 *rows=pool+1;
        u64 low=0, high=pool[0]-1;
        while(low<high) {
            const u64 mid=low+(high-low)/2;
            if(rows[mid*stride]<key) low=mid+1;
            else high=mid;
        }
        const u64 *payload=rows+low*stride+1;
        for(u32 word=0;word<ins->bits;++word) frame[ins->dst+word]=payload[word];''',
    'LibraryAdvanceFrozen': '''const u64 *rows=(const u64 *)ctx->rows+frame[ins->left];
        const u64 index=frame[ins->left+1];
        if(index>=rows[0]) next=ctx->code+ins->imm;
        else {
            frame[ins->left+1]=index+1;
            if(ins->bits==1) frame[ins->dst]=rows[1+index];
            else for(u32 word=0;word<ins->bits;++word) frame[ins->dst+word]=rows[1+index*ins->bits+word];
        }''',
    'LibraryField': 'frame[ins->dst]=frame[ins->left]+ins->imm;',
    'LibraryRead': 'frame[ins->dst]=frame[frame[ins->left]];',
    'LibraryReadRecord': '''const u64 base=ins->flags ? ins->left : frame[ins->left];
        for(u32 word=0;word<ins->bits;++word) frame[ins->dst+word]=frame[base+word];''',
    'LibraryWrite': 'frame[frame[ins->dst]]=frame[ins->left];',
    'LibraryIndex': '''const u64 base=frame[ins->left];
        const u32 index=(u32)frame[ins->right];
        if(index>=frame[base]) EXIT(20,ins->site);
        frame[ins->dst]=base+1+index;''',
    'LibraryCopyArray': '''const u64 length=frame[ins->left];
        for(u64 index=0;index<=length;++index) frame[ins->dst+index]=frame[ins->left+index];''',
    'LibraryReadOptionalEntity': '''const u64 base=ins->flags ? ins->left : frame[ins->left];
        const u64 tag=frame[base], payload=frame[base+1];
        frame[ins->dst]=tag; frame[ins->dst+1]=payload;''',
    'LibraryEqualOptionalEntity': '''const u64 tag=frame[ins->left];
        frame[ins->dst]=((tag==frame[ins->right]) && (!tag || frame[ins->left+1]==frame[ins->right+1])) ^ ins->imm;''',
    'LibraryEqualWords': '''u32 equal=1;
        for(u32 index=0;index<ins->bits;++index) {
            if(frame[ins->left+index]!=frame[ins->right+index]) { equal=0; break; }
        }
        frame[ins->dst]=equal ^ ins->imm;''',
    'LibraryIsOptionalEntityCase': 'frame[ins->dst]=frame[ins->left]==ins->imm;',
    'LibraryOptionalEntityCase': '''const u64 base=ins->flags ? ins->left : frame[ins->left];
        if(frame[base]!=ins->imm) EXIT(INVALID,ins->site);
        frame[ins->dst]=base+1;''',
}

LIBRARY_WORD_LEAF = ('Int', 'Mul_i32_Check', 'Int', 'Add', 'Int', 'LibraryRemPositive', 'Return')

LIBRARY_SEQUENCES = [
    LIBRARY_WORD_LEAF,
    ('Copy', 'Add', 'Int', 'LibraryRemPositive'), ('Add', 'Int', 'LibraryRemPositive'),
    ('Int', 'Convert_i32_fix', 'LibraryDivFixPow2', 'Add_fix'),
    ('Int', 'Mul_i32_Check'), ('Int', 'LibraryRemPositive'), ('Int', 'Convert_i32_fix'),
    ('Convert_i32_fix', 'Int'), ('LibraryDivFixPow2', 'Add_fix'),
    ('LibraryIndexStatic', 'LibraryRead'), ('LibraryIndexStatic', 'LibraryIndexStatic'),
    ('LibraryWrite', 'LibraryIndexStatic'), ('Int', 'Int'), ('Copy', 'Copy'),
    ('Add', 'LibraryBackLess'),
]

def word_leaf_handler(tail):
    body = '''CHARGE_AT(ins->flags,ins->site+1);
const Instruction *leaf=ctx->code+ins->imm;
i32 value=(i32)frame[ins->right];
{
    const Instruction *ins=leaf+1;
    if(__builtin_mul_overflow(value,(i32)leaf[0].imm,&value)) EXIT(OVERFLOW,ins->site);
}
{
    const Instruction *ins=leaf+3;
    if(__builtin_add_overflow(value,(i32)leaf[2].imm,&value)) EXIT(OVERFLOW,ins->site);
}
{
    const Instruction *ins=leaf+5;
    const u32 divisor=(u32)ins->imm, magnitude=value<0 ? 0U-(u32)value : (u32)value;
    const u32 quotient=((u64)magnitude*ins->bits)>>32;
    const u32 residue=magnitude-quotient*divisor;
    const i32 reduced=(i32)(residue>=divisor ? residue-divisor : residue);
    value=value<0 ? -reduced : reduced;
}'''
    if not tail:
        return body + '\nframe[ins->dst]=(u64)value;'
    return body + '''
if(!ctx->depth){ctx->result=(u64)value; const Instruction *ins=leaf+6; EXIT(DONE,ins->site);}
const Link link=ctx->links[--ctx->depth];
frame-=ctx->offset-link.offset;
ctx->offset=link.offset;
frame[link.dst]=(u64)value;
next=ctx->code+link.resume;'''

# 每行是操作码和帧操作数。相同名字要求同格，不同名字要求互异。
LIBRARY_LOOPS = {
    'LoopLocalFields': (
        ('Copy', 'first left'), ('Copy', 'second right'), ('Add', 'first first second'),
        ('Int', 'literal'), ('LibraryRemPositive', 'first first literal'),
        ('Copy', 'left first'), ('Copy', 'first left'), ('Add', 'second first index'),
        ('Int', 'literal'), ('LibraryRemPositive', 'second second literal'),
        ('Copy', 'right second'), ('Add', 'index index unit'),
    ),
    'LoopFixedAccumulation': (
        ('Int', 'literal'), ('Mul_i32_Check', 'value value literal'),
        ('Add', 'value value increment'), ('Int', 'literal'),
        ('LibraryRemPositive', 'value value literal'), ('Convert_i32_fix', 'fixed value'),
        ('Int', 'literal'), ('Convert_i32_fix', 'divisor literal'),
        ('LibraryDivFixPow2', 'fixed fixed divisor'), ('Add_fix', 'sum sum fixed'),
        ('Add', 'index index unit'),
    ),
    'LoopLocalArrayFill': (
        ('LibraryIndexStatic', 'place array index'), ('Add', 'value index initial'),
        ('LibraryWrite', 'place value'), ('Add', 'index index unit'),
    ),
    'LoopLocalArrayUpdate': (
        ('LibraryIndexStatic', 'place array index'), ('LibraryIndexStatic', 'second array index'),
        ('LibraryRead', 'value second'), ('Int', 'literal'), ('Mul_i32_Check', 'value value literal'),
        ('Add', 'value value pass'), ('Int', 'literal'), ('LibraryRemPositive', 'value value literal'),
        ('LibraryWrite', 'place value'), ('LibraryIndexStatic', 'second array index'),
        ('LibraryRead', 'value second'), ('Add', 'sum sum value'), ('Add', 'index index unit'),
    ),
}


def loop_handler(loop_name, body, handlers):
    slots = {}
    statements = []
    written = set()
    for index, (op, operands) in enumerate((*body, ('Less', 'test index limit'))):
        statement = handlers[op]
        dst, *inputs = operands.split()
        if op == 'LibraryRead':
            statement = f'frame[ins->dst]=frame[value_{inputs[0]}];'
        if op == 'LibraryWrite':
            statement = f'frame[value_{dst}]=frame[ins->left];'
        for name, field in zip([dst, *inputs], ('dst', 'left', 'right')):
            slots.setdefault(name, f'body[{index}].{field}' if op != 'Less' else f'less->{field}')
            statement = statement.replace(f'frame[ins->{field}]', f'value_{name}')
        assert 'frame[ins->' not in statement
        statements.append(('less' if op == 'Less' else f'body+{index}', statement))
        if op != 'LibraryWrite':
            written.add(dst)
    less = statements.pop()[1]
    loop = [f'const Instruction *body=ins, *back=body+{len(body)}, *less=ctx->code+back->imm;']
    loop.extend(f'const u32 slot_{name}={expr}; u64 value_{name}=frame[slot_{name}];' for name, expr in slots.items())
    if loop_name == 'LoopLocalFields':
        loop.append('''const u64 divisor=body[4].imm;
const u64 iterations=value_limit-value_index;
if (divisor==body[9].imm && divisor<=__INT32_MAX__/2 && value_left<divisor && value_right<divisor
    && value_index<value_limit && value_limit<=divisor && value_unit==1
    && iterations<=budget && (!back->flags || iterations<=fuel)) {
    budget-=iterations;
    if(back->flags) fuel-=iterations;
    do {
        const u64 first=value_left+value_right;
        value_left=first>=divisor ? first-divisor : first;
        const u64 second=value_left+value_index;
        value_right=second>=divisor ? second-divisor : second;
    } while(++value_index<value_limit);
    value_first=value_left;
    value_second=value_right;
    value_literal=divisor;
    value_test=0;
} else''')
    loop.append('do {')
    loop.extend(f'{{ const Instruction *ins={expr}; (void)ins; {statement} }}' for expr, statement in statements)
    loop.append(f'{{ const Instruction *ins=back; CHARGE_AT(ins->flags,ins->site); }}\n{less}\n}} while(value_test);')
    loop.extend(f'frame[slot_{name}]=value_{name};' for name in slots if name in written)
    loop.append('next=ctx->code+less[1].right;')
    return '\n'.join(loop)


def sequence_name(sequence):
    return ('Pair_' if len(sequence) == 2 else 'Sequence_') + '_'.join(sequence)


def source(ir, blocks=(), traces=(), stable=False, cached=False, region=False, library=False, region_v2=False):
    section = ir.split('pub enum Op {', 1)[1].split('\n}', 1)[0]
    declared = re.findall(r'^    ([A-Z]\w*)(?=\(|\s*[{,])', section, re.M)
    hosts = {name: route for names, route in HOST.items() for name in names.split()}
    ops = declared + ['Step', 'FlatRead', 'FlatWrite']
    expected = set(hosts) | set(INLINE)
    # 冻结裁判使用早期执行形。只接受这些已经登记的历史差异。
    expected -= {'Charge', 'Const', 'ExternCall'} - set(declared)
    if not declared or set(ops) != expected or len(ops) != len(set(ops)):
        raise ValueError(f'操作清单与执行形不匹配：{set(ops) ^ expected}')
    typed = typed_handlers()
    typed.update(LINKED_STORAGE)
    if stable:
        typed.update(STABLE)
    compounds = {'Block_' + str(index): seq for index, seq in enumerate(blocks)}
    paths = {'Trace_' + str(index): trace for index, trace in enumerate(traces)}
    places = {name: 'EXIT(PLACE_BRIDGE,ins->site);' for name in LINKED_PLACES}
    ops += list(typed) + list(compounds) + list(paths) + list(BORROWED_SPAN) + list(LINKED_QUERY) + list(LINKED_EVENTS) + list(places)
    linked = BORROWED_SPAN | LINKED_QUERY | LINKED_EVENTS | places
    if library:
        builtins = library_builtins()
        ops += list(LIBRARY)
        linked |= LIBRARY | builtins
        for tail, name in enumerate(('LibraryCallLeaf', 'LibraryTailLeaf')):
            ops.append(name)
            linked[name] = word_leaf_handler(tail)
        for name, body in LIBRARY_LOOPS.items():
            ops.append(name)
            linked[name] = loop_handler(name, body, LIBRARY | INLINE | typed)
        for sequence in LIBRARY_SEQUENCES:
            name = sequence_name(sequence)
            statements = []
            for operation in sequence:
                statement = (LIBRARY | INLINE | typed)[operation]
                if operation in ('Int', 'Copy'):
                    statement = 'if(!ins->flags) EXIT(HOST,ins->site);\n' + statement
                statements.append(f'{{ {statement} }}')
            ops.append(name)
            linked[name] = '\n++ins; next=ins+1;\n'.join(statements)
        ops += list(builtins)
    if region:
        ops += list(REGION_PAGE)
        linked |= REGION_PAGE
    if region_v2:
        query = '''const ResourceRegionView *region=ctx->region;
            if(!region) EXIT(HOST,ins->site);
            const u64 cursor=(u64)ctx->offset+ins->left+1;
            if(!region->context || region->cursor!=cursor) {
                ctx->result=cursor;
                EXIT(REGION_ENTER,ins->site);
            }
            N3RegionRowV2 row;
            const unsigned found=region_next(region->context,&row);
        '''
        linked['LibraryRegionEntity'] = query + '''frame[ins->dst]=found;
            frame[ins->dst+1]=found ? row.entity.born : 0;'''
        linked['LibraryRegionQuery'] = query + '''if(!found) next=ctx->code+ins->imm;
            else if(ins->flags) frame[ins->dst]=row.entity.born;'''
        linked['LibraryRegionBind'] = '''const ResourceRegionView *region=ctx->region;
            if(!region || !region->fields[ins->imm].kind) EXIT(HOST,ins->site);'''
        ops += ['LibraryRegionEntity', 'LibraryRegionQuery', 'LibraryRegionBind']
        access = {
            'Project': '''if(n3_region_v2_check_root(region->context,field,entity,0)!=N3_OK) EXIT(INVALID,ins->site);''',
            'Read': '''const uint64_t *word;
                if(n3_region_v2_read(region->context,field,entity,0,&word)!=N3_OK) EXIT(INVALID,ins->site);
                frame[ins->dst]=*word;''',
            'Write': '''uint64_t *word;
                const u32 status=n3_region_v2_write(region->context,field,entity,0,&word);
                if(status!=N3_OK) EXIT(INVALID,ins->site);
                *word=frame[ins->left];''',
        }
        field_access = '''const ResourceRegionView *region=ctx->region;
            if(!region || !region->fields[ins->imm].kind) EXIT(HOST,ins->site);
            if(!region->context) { ctx->result=0; EXIT(REGION_ENTER,ins->site); }
            const N3RegionFieldV2 field=region->fields[ins->imm];
        '''
        for name, body in access.items():
            handler = f'LibraryRegion{name}'
            ops.append(handler)
            linked[handler] = field_access + 'const N3RegionEntityV2 entity={0};\n' + body
        ops.append('LibraryRegionReadUnit')
        linked['LibraryRegionReadUnit'] = linked['LibraryRegionRead'].replace('frame[ins->dst]=*word;', '')
        # 静态资源的字位置已证明存在；写屏障完成后用当前描述符取地址。
        address = '''const N3RegionPageV2 *page=region->context->columns[field.column].pages;
            u64 *word=n3_region_v2_address(region->context,field,page,0);
        '''
        linked['LibraryRegionReadValid'] = field_access + address + 'frame[ins->dst]=*word;'
        linked['LibraryRegionWriteValid'] = field_access + '''if(field.kind & N3_REGION_READ_ONLY) EXIT(INVALID,ins->site);
            if(!region->context->columns[field.column].pages[0].dirty
                && n3_region_v2_backup(region->context,field.column,0)!=N3_OK) EXIT(INVALID,ins->site);
        ''' + address + '*word=frame[ins->left];'
        ops += ['LibraryRegionReadValid', 'LibraryRegionWriteValid']
        array = '''const ResourceRegionView *region=ctx->region;
            if(!region || !region->arrays[ins->imm].width) EXIT(HOST,ins->site);
        '''
        array_access = array + '''if(!region->context) { ctx->result=0; EXIT(REGION_ENTER,ins->site); }
            const N3RegionArrayV2 array=region->arrays[ins->imm];
        '''
        for name, statement in {
            'Bind': array,
            'Project': array_access + '''if(n3_region_v2_check_array_root(region->context,array)!=N3_OK) EXIT(INVALID,ins->site);''',
            'Index': array_access + '''
                const u32 shift=64-ins->bits;
                const u64 word=frame[ins->right]<<shift;
                const i64 index=ins->sign ? (i64)word>>shift : (i64)(word>>shift);
                if(index<(-2147483647LL-1) || index>2147483647LL || (!ins->sign && index<0)) EXIT(OUT_OF_BOUNDS,ins->site);
                N3RegionElementV2 element;
                if(n3_region_v2_array_index(region->context,array,(int32_t)index,&element)!=N3_OK) {
                    if(n3_region_v2_stamp(region->context,array.column,0)==1) EXIT(OUT_OF_BOUNDS,ins->site);
                    EXIT(INVALID,ins->site);
                }
                frame[ins->dst]=element.index;
                frame[ins->dst+1]=element.epoch;
                frame[ins->dst+2]=element.stamp;''',
            'Write': array_access + '''
                const N3RegionElementV2 element={frame[ins->dst],frame[ins->dst+1],frame[ins->dst+2]};
                u64 *words;
                if(n3_region_v2_array_write(region->context,array,element,&words)!=N3_OK) EXIT(INVALID,ins->site);
                for(u32 index=0; index<array.width; ++index) {
                    const u64 word=frame[ins->left+index];
                    words[index]=(ins->sign>>index)&1 ? (u64)(i64)(int32_t)word : word;
                }''',
        }.items():
            handler = f'LibraryRegionArray{name}'
            ops.append(handler)
            linked[handler] = statement
        linked['LibraryRegionComponentBind'] = field_access + '''
            const u64 born=ins->flags ? frame[ins->left] : ((u64)ins->sign<<32)|ins->bits;
            const N3RegionEntityV2 entity=n3_region_v2_entity(region->context,born);
            const u64 install=n3_region_v2_component(region->context,field.root_column,entity);
            if(!install) EXIT(INVALID,ins->site);
            frame[ins->dst]=born;
            frame[ins->dst+1]=install;'''
        ops.append('LibraryRegionComponentBind')
        for name, body in access.items():
            handler = f'LibraryRegionComponent{name}'
            ops.append(handler)
            linked[handler] = field_access + '''
                const u64 born=frame[ins->right];
                const u64 install=frame[ins->right+1];
                const N3RegionEntityV2 entity=n3_region_v2_entity(region->context,born);
            ''' + body.replace('field,entity,0', 'field,entity,install')
            if name == 'Project':
                linked[handler] += 'frame[ins->dst]=born; frame[ins->dst+1]=install;'
    wrap_handlers = ('Mul_fix_Wrap', 'Div_fix_Wrap')
    ops = [name for name in ops if name not in wrap_handlers] + list(wrap_handlers)
    ops += list(PROVEN_HANDLERS)
    linked |= PROVEN_HANDLERS
    appended = set(wrap_handlers) | set(PROVEN_HANDLERS)
    selections = proven_selections(typed)
    available = set(ops)
    bodies, report = [], []
    for opcode, name in enumerate(ops):
        route = hosts.get(name, 'inline')
        statement = typed.get(name, linked.get(name, INLINE.get(name, 'EXIT(HOST,ins->site);')))
        if library and 'finish_float(' in statement:
            statement = statement.replace('EXIT(HOST,ins->site)', 'EXIT(FLOAT_BITS,ins->site)')
        if name in ('Copy', 'Equal', 'Int'):
            statement = f'if(!ins->flags) EXIT(HOST,ins->site);\n{statement}'
            route = 'verified_word_or_host'
        if name in ('Call', 'Next'):
            route = 'verified_transfer_or_host'
        if name == 'GuardInout':
            route = 'verified_inout_or_host'
        if name in ('Index', 'Field', 'Read', 'Write'):
            route = 'verified_page_or_host'
        if name in LINKED_STORAGE or name in ('ReadValid', 'WriteValid'):
            route = 'verified_linked_storage'
        if name in BORROWED_SPAN:
            route = 'verified_borrowed_span'
        if name in REGION_PAGE:
            route = 'verified_region_page'
        if name in LINKED_QUERY:
            route = 'linked_query_bridge'
        if name in LINKED_EVENTS:
            route = 'linked_event_bridge'
        if name in places:
            route = 'linked_place_bridge'
        if name in ('OpenArray', 'AdvanceArray'):
            route = 'verified_root_array_or_host'
        if name == 'Return':
            route = 'verified_word_or_host'
        if name in ('OpenFrozen', 'AdvanceFrozen', 'OpenInputs', 'AdvanceInput'):
            route = 'verified_rows_or_host'
        if name == 'Arithmetic32':
            statement = statement.replace('unsigned status=lab_numeric',
                'if(ins->imm==4 && (i32)frame[ins->left]==(-2147483647-1) && (i32)frame[ins->right]==-1){frame[ins->dst]=0; DISPATCH();}\n        unsigned status=lab_numeric')
        if name in compounds:
            from full_blocks import OPERANDS
            statements = []
            for element in compounds[name]:
                part = element if isinstance(element, str) else element[0]
                snippet = typed[part] if part in typed else INLINE[part]
                if part in ('Int', 'Copy', 'Equal'):
                    snippet = f'if(!ins->flags) EXIT(HOST,ins->site);\n{snippet}'
                if not isinstance(element, str):
                    for field, value in zip(OPERANDS, element[1]):
                        snippet = snippet.replace('ins->'+field, f'{value}ULL' if field == 'imm' else f'{value}U')
                statements.append('{\n' + snippet + '\n}')
            statement = '\n++ins;\n'.join(statements[:-1] + ['next=ins+1;\n' + statements[-1]])
            report.append(dict(opcode=opcode, name=name, route=route, sequence=compounds[name]))
        if name in paths:
            from full_traces import trace_body
            statement = trace_body(paths[name], INLINE, typed, cached)
            report.append(dict(opcode=opcode, name=name, route=route, trace=paths[name]))
        exit_only = name in hosts or name in LINKED_QUERY or name in LINKED_EVENTS or name in places or name in ('Todo', 'Yield', 'SpanEnd', 'LibraryHost')
        transfers = name in ('Call', 'Next')
        bodies.append((name, f'static CC unsigned h_{name}(ARGS) {{\n' + ('' if exit_only else 'ENTER();\n') + f'{statement}\n' + ('' if exit_only or transfers else 'DISPATCH();\n') + '}'))
        if name not in compounds and name not in paths:
            entry = dict(opcode=opcode, name=name, route=route)
            if name in selections:
                fact, replaces = selections[name]
                replaces = [original for original in replaces if original in available]
                if replaces:
                    entry['proof'] = dict(fact=fact, replaces=replaces)
            report.append(entry)
    bodies = [body for name, body in bodies if name not in appended] + [body for name, body in bodies if name in appended]
    template = (HERE/'full.c.in').read_text()
    core = template.replace('DECLARATIONS', '\n'.join(f'static Handler h_{name};' for name in ops)).replace('TABLE', ','.join(f'h_{name}' for name in ops)).replace('HANDLERS', '\n'.join(bodies))
    if region:
        bridge = (HERE/'full_region.c.in').read_text()
        root, entry = bridge.split('\n/* ENTRY */\n')
        core = root + '\n' + core + entry
    if region_v2:
        core = '''#include "n3.h"
typedef struct { const N3RegionContextV2 *context; const N3RegionFieldV2 *fields; const N3RegionArrayV2 *arrays; u64 cursor; } ResourceRegionView;
enum { REGION_ENTER=23 };
static inline unsigned region_next(const N3RegionContextV2 *context, N3RegionRowV2 *row) {
    uint64_t page;
    while(n3_region_v2_query_page(context,&page)==N3_OK)
        if(n3_region_v2_query_row(context,page,row)==N3_OK) return 1;
    return 0;
}
''' + core
    return numeric_source()+core, report


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('ir', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--bench-blocks', type=Path)
    parser.add_argument('--fixed-operands', action='store_true')
    parser.add_argument('--closed-traces', action='store_true')
    parser.add_argument('--stable-image', action='store_true')
    parser.add_argument('--cached-loops', action='store_true')
    parser.add_argument('--region-page', action='store_true')
    args = parser.parse_args()
    ir = args.ir.read_text()
    code, report = source(ir, stable=args.stable_image, region=args.region_page)
    if args.bench_blocks:
        from full_blocks import select
        from full_micro import lower
        names = {item['opcode']: item['name'] for item in report}
        typed = typed_handlers()
        if args.stable_image:
            typed.update(STABLE)
        images = [lower(args.bench_blocks/f'{case}.canon', report) for case in 'math calls fields array patch0 patch1 patch3'.split()]
        if args.closed_traces:
            from full_traces import select_traces
            traces = {trace for image in images for _, trace in select_traces(image, names, typed)}
            code, report = source(ir, traces=sorted(traces), stable=args.stable_image, cached=args.cached_loops, region=args.region_page)
        else:
            blocks = {seq for image in images for _, seq in select(image, names, typed, args.fixed_operands)}
            code, report = source(ir, sorted(blocks), region=args.region_page)
    args.output.write_text(code)
    args.output.with_suffix('.json').write_text(json.dumps(report, ensure_ascii=False, indent=2)+'\n')
