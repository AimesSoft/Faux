"""生成已校验局部块的直线段，保留写入次序和失败阶段。"""

def emit_sequence(put, label, cold, idx, sequence, reciprocal):
    regs={}; pointer={}; checked=set(); dirty=set()
    free=iter(range(11,18)); previous=None
    def register(slot, read=True):
        if slot not in regs:
            regs[slot]=next(free)
            if read: put(f'ldr x{regs[slot]},[x0,#{slot*8}]')
        return regs[slot]
    def output(slot):
        dirty.add(slot); return register(slot,False)
    def fault(condition, phase, kind):
        dest=label(f'super_{idx}_{phase}_{kind}')
        put(f'b.{condition} {dest}'); cold.append((dest,16+phase*8+kind))
    def address(place):
        category,value=pointer[place]
        return f'[x4,#{value*8}]' if category=='const' else f'[x4,x{register(value)},lsl #3]'
    # x7 保持字节码基址；x1 在整个融合段内保持失败 PC。
    loop=sequence[-1][0]=='Step'
    if loop:
        for op,args in sequence:
            inputs={'Index':args[1:2],'Add':args[1:],'Step':[args[0],args[1],args[2][1]] if op=='Step' else []}.get(op,[])
            for slot in inputs:
                if isinstance(slot,int) and all(slot!=prior[1][0] for prior in sequence if prior[0] in ('Read','MulImm','RemImm')):register(slot)
        put(label(f'super_loop_{idx}')+':')
    for phase,(op,args) in enumerate(sequence):
        if op in ('Index','Field'):
            dst,key=args
            if op=='Index':
                source=register(key)
                if key not in checked:put(f'cmp x{source},x5');fault('hs',phase,4);checked.add(key)
                pointer[dst]=('slot',key)
            else:pointer[dst]=key
        elif op=='Read':
            dst,place=args; result=output(dst)
            if previous and previous[0]==pointer[place] and previous[1]==dst: continue
            put(f'ldr x{result},{address(place)}')
        elif op=='Write':
            place,source=args; put(f'str x{register(source)},{address(place)}');previous=(pointer[place],source)
        elif op=='Add':
            dst,left,right=args; lhs=register(left);rhs=register(right);out=output(dst)
            put(f'adds w{out},w{lhs},w{rhs}');fault('vs',phase,1);put(f'sxtw x{out},w{out}')
        elif op=='MulImm':
            dst,src,(_,value)=args; source=register(src);out=output(dst)
            put(f'mov w19,#{value}\nsmull x{out},w{source},w19\ncmp x{out},w{out},sxtw');fault('ne',phase,1)
        elif op=='RemImm':
            dst,src,(_,value)=args; source=register(src);out=output(dst)
            if reciprocal:
                shift=32+value.bit_length()-1; magic=((1<<shift)+value-1)//value
                assert value>1 and (1<<shift)%value and (1<<31)*value < (1<<shift)
                put(f'movz x19,#{magic&65535}\nmovk x19,#{magic>>16},lsl #16\nmul x19,x{source},x19\nasr x19,x19,#{shift}\nsub w19,w19,w{source},asr #31')
            else:put(f'mov w19,#{value}\nsdiv w19,w{source},w19')
            put(f'mov w20,#{value}\nmsub w{out},w19,w20,w{source}\nsxtw x{out},w{out}')
        elif op=='Step':
            index,limit,(_,one,test,_,_)=args
            value=register(index); bound=register(limit); step=register(one);out=output(index)
            # 保存投影使用的旧下标，再更新计数。
            for slot,(category,offset) in list(pointer.items()):
                assert category=='slot' and offset==index or category=='const'
                if category=='slot':pointer[slot]=('old',index)
            if any(kind=='old' for kind,_ in pointer.values()):put(f'mov x19,x{value}')
            put(f'adds w{out},w{value},w{step}');fault('vs',phase,1);put(f'sxtw x{out},w{out}\ncmp x8,#0');fault('eq',phase,2);put(f'sub x8,x8,#1\ncmp w{out},w{bound}\nb.lt '+label(f'super_loop_{idx}'))
            for slot,(category,_) in list(pointer.items()):
                if category=='old':put(f'str x19,[x0,#{slot*8}]');del pointer[slot]
            put(f'str xzr,[x0,#{test*8}]')
        else: raise ValueError(op)
    for slot,(category,value) in tuple(pointer.items()):
        if category=='const':put(f'mov x19,#{value}\nstr x19,[x0,#{slot*8}]');del pointer[slot]
    for slot,(category,value) in pointer.items():
        assert category=='slot'
        put(f'str x{register(value)},[x0,#{slot*8}]')
    for slot in sorted(dirty):put(f'str x{regs[slot]},[x0,#{slot*8}]')
