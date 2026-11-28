"""生成 Darwin AArch64 静态解释段。操作码与操作数来自同一份降级结果。"""
from lower import cases,lower,combine,field_reads
from superops import emit_sequence

variants=['direct','central','wide','variable','scaled','cache1','cache2','aligned','prefetch','datahint','copy','fused','batch','inlinecold','reverse','selected']
followup=['aggregate','looped','tuned','packed64','fieldread']

def encode(mode):
    handlers={}; images={}
    for case in cases:
        unit=lower(case,window=mode!='copy',fuse=mode in ('fused','batch','selected',*followup))
        specialized=mode in ('aggregate','looped','tuned') and case in ('fields','array')
        if specialized:unit=combine(unit,case,mode!='aggregate')
        if mode=='fieldread' and case=='fields':unit=field_reads(unit)
        cache=[v for v in ['start','i'][:0 if specialized else {'cache1':1,'cache2':2,'selected':2,**dict.fromkeys(followup,2)}.get(mode,0)] if v in unit['slots']]; cache=[unit['slots'][v] for v in cache]
        def key(op,args):return (op,args) if op.startswith('Super') else (op,tuple(cache.index(x)+1 if isinstance(x,int) and x in cache else 0 for x in args))
        lengths=[1+len(args) if mode=='variable' else 8 if mode in ('wide','packed64') else 4 for op,args in unit['ops']]; offsets=[0]; pool=[]; stream=[]; faults=[]
        for size in lengths:offsets.append(offsets[-1]+size)
        def addr(label):return offsets[unit['labels'][label]]
        for index,(op,args) in enumerate(unit['ops']):
            opcode=handlers.setdefault(key(op,args),len(handlers)); data=[opcode]; site=unit['sites'][index]; second=None
            for arg in (() if op.startswith('Super') else args):
                if isinstance(arg,int): data.append(arg if mode=='scaled' else arg*8); continue
                if arg[0]=='label':value=addr(arg)
                elif arg[0]=='const':value=arg[1]
                else:
                    _,one,test,dest,second=arg; value=one*8+(test*8<<8)+(addr(dest)<<16)
                if value not in pool:pool.append(value)
                data.append(pool.index(value)*8)
            if mode=='packed64':data=[data[0],0,*[byte for operand in data[1:] for byte in operand.to_bytes(2,'little')]]
            assert all(0<=v<256 for v in data)
            stream.extend(data+[0]*(lengths[index]-len(data))); faults.append((offsets[index],site,second,op))
            if op.startswith('Super'):
                unit.setdefault('subsites',{})[offsets[index]]=[(subsite,subargs[2][4] if subop=='Step' else None) for subsite,(subop,subargs) in zip(unit['details'][index],args)]
        images[case]=(unit,cache,pool,stream,faults)
    return handlers,images

def generate(mode):
    handlers,images=encode(mode);name='lab_'+mode;cold=[]
    asm=[]; put=asm.append
    def label(tag):return f'L_{mode}_{tag}'
    def table():return label('table')
    def branch():
        put('ldrb w17,[x1]\nldr x17,[x6,x17,lsl #3]\nbr x17')
    def dispatch():
        if mode=='central':put('b '+label('dispatch'))
        else:branch()
    put('.text\n.p2align 4\n.globl _'+name+'\n_'+name+':'); put('stp x19,x20,[sp,#-32]!\nstr x21,[sp,#16]\nmov x21,sp\nmov x7,x1\nldp x8,x9,[x3]\nldr x10,[x3,#16]\nldp x19,x20,[x3,#32]'); put(f'adrp x6,{table()}@PAGE\nadd x6,x6,{table()}@PAGEOFF'); put(label('dispatch')+':'); branch()
    entries=list(handlers.items()); entries=entries[::-1] if mode=='reverse' else entries
    for (op,tags),idx in entries:
        if mode=='aligned':put('.p2align 6')
        put(label(idx)+':'); width=1+len(tags) if mode=='variable' else 8 if mode in ('wide','packed64') else 4
        if op.startswith('Super'):
            emit_sequence(put,label,cold,idx,tags,mode=='tuned');put('add x1,x1,#4');dispatch();continue
        if mode=='prefetch':put('prfm pldl1keep,[x1,#64]')
        if mode!='variable' and tags:put('ldr x17,[x1]' if mode=='packed64' else 'ldr w17,[x1]')
        def arg(i):
            reg=14+i
            put(f'ldrb w{reg},[x1,#{i+1}]' if mode=='variable' else f'ubfx x{reg},x17,#{16*(i+1)},#16' if mode=='packed64' else f'ubfx w{reg},w17,#{8*(i+1)},#8'); return reg
        def get(i,r,imm=False):
            if tags[i] and not imm:put(f'mov x{r},x{18+tags[i]}');return
            reg=arg(i); base=2 if imm else 0; scale=',lsl #3' if mode=='scaled' and not imm else '';put(f'ldr x{r},[x{base},x{reg}{scale}]')
        def store(i,r):
            if tags[i]:put(f'mov x{18+tags[i]},x{r}');return
            reg=arg(i); scale=',lsl #3' if mode=='scaled' else '';put(f'str x{r},[x0,x{reg}{scale}]')
        def fail(cond,kind):
            if mode!='inlinecold':put(f'b.{cond} '+label('err'+str(kind)));return
            inv={'vs':'vc','ne':'eq','eq':'ne','hs':'lo'}[cond];put(f'b.{inv} 1f\nmov w11,#{kind}\nb '+label('done')+'\n1:')
        def charge(fuel,step=False):
            if mode=='batch' and step:put('ldr x13,[x3,#56]\ncbnz x13,2f')
            put('cmp x8,#0');fail('eq',5 if step else 2);put('sub x8,x8,#1')
            if mode=='batch' and step:put('2:')
            if fuel:put('cmp x9,#0');fail('eq',3);put('sub x9,x9,#1')
        if op in ('Add','Less','FixAdd','MulImm','RemImm'):
            get(1,11);get(2,12,op in ('MulImm','RemImm'))
            if op=='Add':put('adds w11,w11,w12');fail('vs',1);put('sxtw x11,w11')
            if op=='FixAdd':put('adds x11,x11,x12');fail('vs',1)
            if op=='Less':put('cmp w11,w12\ncset x11,lt')
            if op=='MulImm':put('smull x11,w11,w12\ncmp x11,w11,sxtw');fail('ne',1)
            if op=='RemImm':put('sdiv w13,w11,w12\nmsub w11,w13,w12,w11\nsxtw x11,w11')
            store(0,11)
        elif op in ('Int','Field','Index','Read','ToFix','Quarter','Copy'):
            get(1,11,op in ('Int','Field'))
            if op=='Index':put('cmp x11,x5');fail('hs',4)
            if op=='Read':
                if mode=='datahint':put('add x13,x4,x11,lsl #3\nprfm pldl1keep,[x13,#64]')
                put('ldr x11,[x4,x11,lsl #3]')
            if op=='ToFix':put('lsl x11,x11,#32')
            if op=='Quarter':put('asr x12,x11,#63\nadd x11,x11,x12,lsr #62\nasr x11,x11,#2')
            store(0,11)
        elif op=='FieldRead':
            get(2,11,True);store(0,11);put('ldr x11,[x4,x11,lsl #3]');store(1,11)
        elif op=='Write':
            get(0,11);get(1,12)
            if mode=='datahint':put('add x13,x4,x11,lsl #3\nprfm pstl1keep,[x13,#64]')
            put('str x12,[x4,x11,lsl #3]')
        elif op=='Branch':get(0,11);get(1,12,True);get(2,13,True);put('cmp x11,#0\ncsel x12,x12,x13,ne\nadd x1,x7,x12');dispatch();continue
        elif op=='Step':
            get(0,11);get(2,12,True);put('and x13,x12,#255\nldr x13,[x0,x13]\nadds w11,w11,w13');fail('vs',1);put('sxtw x11,w11');store(0,11);charge(False,True); get(1,13);put(f'cmp w11,w13\ncset x13,lt\nubfx x14,x12,#8,#8\nstr x13,[x0,x14]\nlsr x12,x12,#16\nadd x12,x7,x12\nadd x1,x1,#{width}\ncsel x1,x12,x1,lt');dispatch();continue
        elif op.startswith(('Call','Next')) or op=='Back':
            charge(op.endswith('Fuel'));get(0,11,True)
            if op!='Back':
                if op.startswith('Call'):put('add x10,x10,#1')
                put(f'add x12,x1,#{width}\nstr x12,[sp,#-16]!')
            put('add x1,x7,x11');dispatch();continue
        elif op=='Return':put('ldr x1,[sp],#16');dispatch();continue
        elif op=='Exit':put('mov w11,#0\nb '+label('done'));continue
        else:raise ValueError(op)
        put(f'add x1,x1,#{width}');dispatch()
    for kind in range(1,6):put(label('err'+str(kind))+f':\nmov w11,#{kind}\nb '+label('done'))
    for dest,kind in cold:put(f'{dest}:\nmov w11,#{kind}\nb '+label('done'))
    put(label('done')+':\nstp x8,x9,[x3]\nstr x10,[x3,#16]\nsub x1,x1,x7\nstr x1,[x3,#24]\nstp x19,x20,[x3,#32]\nmov w0,w11\nmov sp,x21\nldr x21,[sp,#16]\nldp x19,x20,[sp],#32\nret');put('.section __DATA_CONST,__const\n.p2align 3\n'+table()+':');put('\n'.join('.quad '+label(i) for i in range(len(handlers))))
    return '\n'.join(asm),images
