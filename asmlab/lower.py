"""仅为七份封闭执行形生成热区。入口与原文绑定，不接收外部机器码或字节流。"""
import json
from pathlib import Path

lab=Path(__file__).resolve().parent
cases='math calls fields array patch0 patch1 patch3'.split()

def read(case):
    text=(lab/'build/inputs'/f'{case}.exec').read_text(); lines=text.splitlines(); regions={}
    for line in lines[1:]:
        if line.startswith('region '):
            _,region,header=line.split(' ',2); regions[region]=json.loads(header),[]
        else:
            site,_,op,args=line.split(' ',3); regions[region][1].append((site,op,json.loads(args)))
    return text,json.loads(lines[0]),regions

def lower(case,window=True,fuse=False,batch=False):
    text,cfg,regions=read(case); root=regions['tick'][1]; begin=next(i for i,row in enumerate(root) if row[1]=='Less'); end=max(i for i,row in enumerate(root) if row[1]=='Back')+1
    ops=[]; labels={}; slots={}; ptrs=set(); sites=[]; children=[]; block=None
    def slot(name):return slots.setdefault(name,len(slots))
    def emit(site,op,*args):ops.append((op,args)); sites.append(site)
    def region(name,start,stop,bind,metered,path):
        nonlocal block
        head,rows=regions[name]; pos={r[0]:i for i,r in enumerate(rows)}
        def cell(key):return slot(bind.get(key,path+key))
        def target(pc):return ('label',path,pc)
        pc=start
        while pc<stop:
            site,op,args=rows[pc]; labels[target(pc)]=len(ops); args=[args] if isinstance(args,str) else args
            if fuse and op=='Add' and pc+1<stop and rows[pc+1][1]=='Back':
                back,_,dest=rows[pc+1]; test=pos[dest]; cond=rows[test][2]; branch=rows[test+1][2]
                assert args==[cond[1],cond[1],'one'] and branch[0]==cond[0] and pos[branch[1]]==test+2 and pos[branch[2]]==pc+2
                # 三个操作数指向描述符；两个冷出口分别保留加法和回边位点。
                emit(site,'Step',cell(args[0]),cell(cond[2]),('step',cell('one'),cell(cond[0]),target(test+2),back)); pc+=2; continue
            if op in ('Add','Less','FixAdd'):emit(site,op,*map(cell,args))
            elif op in ('Int','MulImm','RemImm'):emit(site,op,*map(cell,args[:-1]),('const',args[-1]))
            elif op in ('ToFix','Quarter'):emit(site,op,*map(cell,args))
            elif op=='Branch':emit(site,op,cell(args[0]),target(pos[args[1]]),target(pos[args[2]]))
            elif op=='Back':emit(site,op,target(pos[args[0]])); assert not metered
            elif op in ('Index','Field'):
                dst,base,key=args; assert name=='tick' and block in (None,base); block=base; ptrs.add(dst)
                emit(site,op,cell(dst),cell(key) if op=='Index' else ('const',sorted(cfg['layouts']['Point']['Record']).index(key)))
            elif op in ('Read','Write'):emit(site,op,*map(cell,args))
            elif op in ('Call','Next'):
                dst=args[0]; callee=args[1] if op=='Call' else head['lower']; actual=args[-1]; assert list(actual)==['value'] and actual['value']==dst
                child=path+str(pc)+'/'; arg=bind.get(dst,path+dst); binding={'value':arg} if window else {}; argslot=slot(binding.get('value',child+'value'))
                if not window:emit(site,'Copy',argslot,cell(dst))
                emit(site,op+('Fuel' if metered else ''),('label',child,0)); children.append((callee,0,len(regions[callee][1]),binding,metered or regions[callee][0]['owner'] is not None,child))
                if not window:emit(site,'Copy',cell(dst),argslot)
            elif op=='Return':assert args==['value']; emit(site,'Return')
            else:raise ValueError(f'热区不支持 {op}')
            pc+=1
        labels[target(stop)]=len(ops)
    region('tick',begin,end,{},False,''); emit(root[end][0],'Exit')
    while children: region(*children.pop(0))
    assert len(slots)<=32
    return locals()

def combine(unit, case, loops):
    ops, sites, labels = (unit[key] for key in ('ops','sites','labels'))
    patterns = {
        'fields': [('Field Field Read Field Read Add RemImm Write Field Field Read Add RemImm Write', 'Fields')],
        'array': [('Index Add Write', 'Init'), ('Index Index Read MulImm Add RemImm Write Index Read Add', 'Update')],
    }
    groups=[]
    for pattern, name in patterns.get(case, []):
        sequence=pattern.split(); width=len(sequence)
        matches=[pc for pc in range(len(ops)) if [op for op,_ in ops[pc:pc+width]] == sequence]
        assert len(matches)==1
        pc=matches[0]; end=pc+width
        if loops:
            assert ops[end][0]=='Step'; end+=1
            assert labels[ops[end-1][1][2][3]]==pc
        assert not (set(labels[label] for label in {arg for op,args in ops for arg in args if isinstance(arg,tuple) and arg[0]=='label'} | {args[2][3] for op,args in ops if op=='Step'}) & set(range(pc+1,end)))
        groups.append((pc,end,name))
    return replace_groups(unit,[(start,end,'Super'+name,tuple(ops[start:end])) for start,end,name in groups])

def field_reads(unit):
    ops, labels = (unit[key] for key in ('ops','labels'))
    targets={labels[arg] for op,args in ops for arg in args if isinstance(arg,tuple) and arg[0]=='label'}
    targets.update(labels[args[2][3]] for op,args in ops if op=='Step')
    groups=[]
    for pc,((first,field),(second,read)) in enumerate(zip(ops,ops[1:])):
        if first=='Field' and second=='Read' and read[1]==field[0] and pc+1 not in targets:
            groups.append((pc,pc+2,'FieldRead',(field[0],read[0],field[1])))
    return replace_groups(unit,groups)

def replace_groups(unit, groups):
    ops, sites, labels = (unit[key] for key in ('ops','sites','labels'))
    new_ops=[]; new_sites=[]; remap={}; details={}; ends={pc:(end,op,args) for pc,end,op,args in groups}
    pc=0
    while pc<len(ops):
        remap[pc]=len(new_ops); new_sites.append(sites[pc])
        if pc in ends:
            end,op,args=ends[pc]; details[len(new_ops)] = sites[pc:end]
            new_ops.append((op,args)); pc=end
        else:
            new_ops.append(ops[pc]); pc+=1
    return dict(unit,ops=new_ops,sites=new_sites,labels={label:remap[index] for label,index in labels.items() if index in remap},details=details)
