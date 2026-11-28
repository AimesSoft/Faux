"""同一份操作语义展开为普通段和循环段，目标 ABI 由 clang 选择。"""
from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from core import encode
from portable.ranges import prove

modes=('threaded','early','operand','proved','combined')
values={
    'Less':'OUT = (i32)LEFT < (i32)RIGHT;', 'Int':'OUT = LEFT;',
    'Add':'ADD32(OUT,LEFT,RIGHT,FAULT);', 'MulImm':'MUL32(OUT,LEFT,RIGHT,FAULT);',
    'RemImm':'OUT = (i32)LEFT % (i32)RIGHT;', 'ToFix':'OUT = LEFT << 32;',
    'Quarter':'OUT = (i64)LEFT / 4;', 'FixAdd':'ADD64(OUT,LEFT,RIGHT,FAULT);',
    'Field':'OUT = LEFT;', 'Index':'if (LEFT >= ctx->length) STOP(BOUNDS); OUT = LEFT;',
    'Read':'OUT = block[LEFT];', 'Write':'block[OUT] = LEFT;',
}

def value(op,args,phase,fast=False):
    text=values[op]
    if fast and op=='Index':text='OUT = LEFT;'
    if fast and op=='RemImm':text='OUT = reduce((i32)LEFT, RIGHT);'
    if fast and op=='MulImm':text='OUT = (i32)LEFT * (i32)RIGHT;'
    if fast and op=='Add':text='OUT = (i32)LEFT + (i32)RIGHT;'
    for key,val in zip(('OUT','LEFT','RIGHT'),args):text=text.replace(key,val)
    return text.replace('FAULT',str(phase+1)).replace('BOUNDS',str(phase+4))

def loop(op,sequence,proof):
    slots=sorted({arg for _,args in sequence for arg in args if isinstance(arg,int)} | set(sequence[-1][1][2][1:3]))
    reg=lambda slot:f'cell{slot}'
    inputs=lambda args:[reg(arg) if isinstance(arg,int) else str(arg[1]) for arg in args]
    index,bound,(_,step,test,_,_)=sequence[-1][1]; idx,lim,inc=map(reg,(index,bound,step))
    guards,hits=prove(sequence);eligible=' && '.join(guards)
    def body(fast):
        lines=['do {']
        for phase,(kind,args) in enumerate(sequence):
            stage=16+8*phase
            if kind=='Step':
                lines+=[f'{idx}++;' if fast else f'ADD32({idx},{idx},{inc},{stage+1});',f'CHARGE(budget,{stage+2});']
            else:lines.append(value(kind,inputs(args),stage,fast and phase in hits))
        return '\n'.join(lines+[f'}} while ((i32){idx}<(i32){lim});'])
    init='\n'.join(f'u64 {reg(slot)}=frame[{slot}];' for slot in slots)
    finish='\n'.join(f'frame[{slot}]={reg(slot)};' for slot in slots if slot!=test)
    return init+'\n'+(f'if ({eligible}) {{\n{body(True)}\n}} else ' if proof and hits else '')+'{\n'+body(False)+'\n}\n'+finish+f'\nframe[{test}]=0;'

def source(mode, replacements=None):
    _,images=encode('tuned'); handlers={}; immediates={}
    for unit,cache,pool,stream,sites in images.values():
        assert max(path.count('/') for _,path,_ in unit['labels'])<=8,'返回栈容量不够'
        for (pc,_,_,op),(_,args) in zip(sites,unit['ops']):
            code=stream[pc]; handlers[code]=(op,args,cache)
            for pos,arg in enumerate(args):
                if isinstance(arg,tuple) and arg[0]=='const':immediates.setdefault((code,pos),set()).add(arg[1])
    codebook=[]; bodies=[]
    for code,(op,args,cache) in sorted(handlers.items()):
        name=f'h{code}_{op}'; codebook.append(name)
        straight=op not in ('Exit','Return','Step','Branch','Call','NextFuel')
        early=straight and mode in ('early','combined'); body=['const u8 *next=pc+4;','u64 *block=ctx->block;']
        if early:body.append('Handler *ahead=table[next[0]];')
        if mode=='operand' and straight and not op.startswith('Super') and len(args)>1 and isinstance(args[1],int):body.append('__builtin_prefetch(frame+(pc[2]>>3),0,3);')
        def operand(pos,arg):
            if isinstance(arg,int):return ('cacheA','cacheB')[cache.index(arg)] if arg in cache else f'frame[pc[{pos+1}]>>3]'
            if arg[0]=='const' and mode in ('proved','combined') and len(immediates[code,pos])==1:return str(arg[1])
            return f'ctx->pool[pc[{pos+1}]>>3]'
        if op.startswith('Super'):body.append(loop(op,args,mode in ('proved','combined')))
        else:
            operands=[operand(pos,arg) for pos,arg in enumerate(args)]
            if op in values:body.append(value(op,operands,0))
            elif op=='Branch':body.append('next=ctx->base+('+operands[0]+'?'+operands[1]+':'+operands[2]+');')
            elif op=='Step':
                dest,bound,desc=operands
                body+= [f'u64 desc={desc};',f'ADD32({dest},{dest},frame[(desc&255)>>3],1);','CHARGE(budget,5);',f'u64 again=(i32){dest}<(i32){bound};','frame[((desc>>8)&255)>>3]=again; if(again)next=ctx->base+(desc>>16);']
            elif op in ('Call','NextFuel'):
                body+=['CHARGE(budget,2);','CHARGE(fuel,3);' if op=='NextFuel' else 'ctx->meter[2]++;',f'*ret++=next; next=ctx->base+{operands[0]};']
            elif op=='Return':body.append('next=*--ret;')
            elif op=='Exit':body.append('STOP(0);')
            else:raise ValueError(op)
        if op!='Exit':body.append('JUMP('+('ahead' if early else 'table[*next]')+');')
        generated='\n'.join(body)
        if replacements and name in replacements:
            from hashlib import sha256
            digest, replacement=replacements[name]
            if sha256(generated.encode()).hexdigest()!=digest:raise ValueError('处理段语义已变化：'+name)
            generated=replacement.replace('GENERATED_BODY',generated)
        bodies.append('static CC unsigned '+name+'(ARGS){\n'+generated+'\n}')
    if replacements and set(replacements)-set(codebook):raise ValueError('替换表含未知处理段')
    template=Path(__file__).with_name('core.c.in').read_text()
    return template.replace('LAB_ENTRY','lab_'+mode).replace('DECLS','\n'.join('static Handler '+name+';' for name in codebook)).replace('ENTRIES',','.join(codebook)).replace('BODIES','\n'.join(bodies))
