"""按实际 Mach-O 处理段地址核对静态指令数；不把指令数当微操作数。"""
import json,re,subprocess
from core import generate
from lower import lab

result={}
for mode in ('direct','central','variable','selected','packed64','looped','tuned','fieldread'):
    _,images=generate(mode)
    source=lab/'build/vm/src'/f'{mode}.S'
    obj=lab/'build'/f'audit-{mode}.o'
    subprocess.run(['cc','-c','-Wa,-L',source,'-o',obj],check=True)
    disassembly=subprocess.check_output(['xcrun','llvm-objdump','-d','--no-show-raw-insn',obj],text=True)
    mapping={}
    for case,(_,_,_,stream,sites) in images.items():
        for offset,_,_,op in sites:
            entry=mapping.setdefault(stream[offset],dict(op=op,cases=[]))
            assert entry['op']==op, '同一操作码有不同语义'
            if case not in entry['cases']:entry['cases'].append(case)
    active=None
    labels=re.compile(rf'^[0-9a-f]+ <L_{mode}_(.+)>:$')
    instruction=re.compile(r'^\s*([a-f0-9]+):\s+(.*)$')
    for line in disassembly.splitlines():
        if label:=labels.match(line):
            name=label[1]
            if name.isdecimal():
                active=mapping[int(name)]
                active['instructions']=[]
            elif not name.startswith('super_loop_'):active=None
        elif active is not None and (match:=instruction.match(line)):
            active['instructions'].append(dict(offset=int(match[1],16),asm=match[2].replace('\t',' ')))
    for entry in mapping.values():
        body=entry['instructions']; assert body, '反汇编缺处理段'
        entry['fallthrough']=len(body)
        back=next((index+1 for index,line in enumerate(body) if re.search(r'\bb\.lt\b.*<L_.*_super_loop_',line['asm'])),None)
        if back is not None:
            branch=body[back-1]['asm'].split()[1]; target=int(branch.rstrip(','),16)
            start=next(index for index,line in enumerate(body) if line['offset']==target)
            entry['loop_taken']=back-start
            entry['loop_setup']=start
    result[mode]=mapping
(lab/'raw/hot-audit.json').write_text(json.dumps(result,indent=1))
