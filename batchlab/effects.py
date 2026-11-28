"""检查已经织入的执行形；只给有证据的位置和运算签发实验凭证。"""
import json
import sys
from collections import Counter
from pathlib import Path


def decode(path):
    regions = {}
    for line in path.read_text().strip().splitlines()[1:]:
        if line.startswith('region '):
            _, name, header = line.split(' ', 2)
            steps = []
            regions[name] = (json.loads(header), steps)
        else:
            site, _, text = line.split(' ', 2)
            op, _, args = text.partition(' ')
            steps.append((site, op, json.loads(args) if args else None))
    return regions


def queries(steps):
    for index, (site, op, args) in enumerate(steps):
        if op not in ('OpenEntities', 'OpenQuery'): continue
        header = steps[index+1][0]
        end = max(pc for pc in range(index+1,len(steps)) if steps[pc][1:] == ('Back',header))
        yield index, end, site


def inspect(regions, name, start, end, chain=()):
    header, steps = regions[name]
    body = steps[start:end+1]
    reasons, gpu, roots, defs = set(), set(), {}, {}
    reads = Counter(args[1] for _,op,args in body if op=='Read')
    uses = Counter()
    for _,op,args in body:
        if isinstance(args,list):
            for arg in args[1:]:
                if isinstance(arg,str): uses[arg]+=1
    for index,(site,op,args) in enumerate(body):
        if op in ('OpenEntities','OpenQuery'):
            if index or chain: reasons.add('嵌套查询未证明读列与写列分离')
            if op=='OpenQuery' and args[2]: reasons.add('实体对可能共用同一实体')
        elif op=='AdvanceEntity': roots[args[0]]='行号'
        elif op in ('Local','ReadOnlyLocal'):
            roots[args[0]]='行号槽' if roots.get(args[1])=='行号' else '私有'
        elif op=='Case': roots[args[0]]=roots.get(args[1])
        elif op=='Read' and roots.get(args[1])=='行号槽': roots[args[0]]='行号'
        elif op=='EntityComponent':
            if roots.get(args[1])!='行号': reasons.add('实体来源不是当前游标')
            else: roots[args[0]]='本行'
        elif op in ('Field','Index','Key'): roots[args[0]]=roots.get(args[1])
        elif op=='Resource': roots[args[0]]='资源'
        elif op=='Write':
            root=roots.get(args[0]); expression=defs.get(args[1]); reduction=False
            if root is None and not chain and expression and expression[0]=='Numeric':
                _,(_,operator,left,right)=expression
                reduction=(operator=='Add' and defs.get(left)==('Read',[left,args[0]]) and
                           reads[args[0]]==uses[left]==uses[args[1]]==1 and any(
                               prev=='Local' and data[0]==args[0] for _,prev,data in steps[:start]))
            if root not in ('本行','私有') and not reduction:
                reasons.add('写资源' if root=='资源' else '写循环外状态，未证明为独立归约')
        elif op in ('Call','Next'):
            target=args[1] if op=='Call' else header['lower']
            if target in (*chain,name): reasons.add('递归调用')
            else:
                blockers,extra=inspect(regions,target,0,len(regions[target][1])-1,(*chain,name))
                reasons.update(blockers);gpu.update(extra)
        elif op=='Return' and not chain: reasons.add('提前返回，后续行不一定执行')
        elif op=='Back' and (chain or args!=body[-1][2]): reasons.add('内层回边未证明有界')
        elif op=='Builtin' and args[1] not in ('Min','Max','Abs'): reasons.add('未支持的内建操作：'+str(args[1]))
        elif op not in {'Field','Index','Key','RegistryLookup','Int','Read','Write','Numeric','Convert','Equal','Branch','Jump','Mark','Copy','AdvanceQuery','Back','PackSum','Return','Builtin','PackRecord','IsCase'}:
            reasons.add('未允许的操作：'+op)
        if isinstance(args,list) and args and isinstance(args[0],str):
            if op not in ('Write','Put','Branch','AdvanceQuery'): defs[args[0]]=(op,args)
            layout=str(header['slots'].get(args[0],''))
            if any(tag in layout for tag in ('array<','map<','f32','f64',"'text'")): gpu.add('动态集合、文本或 sim 浮点')
    return reasons,gpu


def report(path):
    regions=decode(path)
    for name,(_,steps) in regions.items():
        for start,end,site in queries(steps):
            blockers,extra=inspect(regions,name,start,end)
            print(json.dumps(dict(region=name,site=site,start=start,end=end,batch=not blockers,
                gpu=not(blockers|extra),reasons=sorted(blockers|extra)),ensure_ascii=False))


if __name__=='__main__': report(Path(sys.argv[1]))
