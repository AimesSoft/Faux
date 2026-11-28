"""只模型化具体的成功路径；不把机器块吞吐换算成整帧时间。"""
import json,re,subprocess
from collections import deque
from emit import modes
from lower import lab

def instructions(lines):
    result=[];labels={}
    for line in lines:
        line=re.split(r';|##',line)[0].strip()
        if not line or line.startswith('.'):continue
        if line.endswith(':'):labels[line[:-1]]=len(result)
        else:result.append(line)
    return result,labels

def success(lines):
    code,labels=instructions(lines);queue=deque([(0,[])]);seen=set()
    while queue:
        index,path=queue.popleft()
        if index in seen or index>=len(code):continue
        seen.add(index);line=code[index];path=path+[line];op=line.split()[0];dest=line.split()[-1]
        if op=='br' or op.startswith('jmp') and '*' in line:return path
        if op.startswith('ret'):continue
        if dest in labels:queue.append((labels[dest],path))
        if op not in ('b','jmp','jmpq'):queue.append((index+1,path))
    return []

def loops(lines):
    for index,line in enumerate(lines):
        if 'Inner Loop Header' not in line:continue
        name=line.split(':')[0];end=next((pos for pos in range(index+1,len(lines)) if re.search(r'\b'+name+r'\s*(;.*|##.*)?$',lines[pos])),None)
        if end is not None:yield instructions(lines[index:end+1])[0]

def analyze(model,triple,title,body):
    tool='/opt/homebrew/opt/llvm/bin/llvm-mca';cmd=[tool,'-mtriple='+triple,'-mcpu='+model,'-iterations=100'];labels=sorted(set(re.findall(r'\bL(?:BB\w+|_tuned_\w+)','\n'.join(body))));proc=subprocess.run(cmd,input='\n'.join(body+[name+':' for name in labels])+'\n',text=True,capture_output=True)
    if proc.returncode:raise ValueError((title,proc.stderr,body))
    report=proc.stdout
    value=lambda key:float(re.search('^'+key+r':\s*([\d.]+)',report,re.M)[1]);return dict(model=model,section=title,ins=len(body),cycles100=value('Total Cycles'),rt=value('Block RThroughput'),body=body,report=report)

rows=[]
for arch,triple,models in [('arm64','aarch64-apple-darwin',['apple-m5']),('x86_64','x86_64-apple-darwin',['znver4','alderlake'])]:
    text=(lab/'build/portable'/triple/arch/'proved.s').read_text();chunks=re.split(r'^_h\d+_(\w+):',text,flags=re.M)
    for ordinal,(name,section) in enumerate(zip(chunks[1::2],chunks[2::2])):
        lines=section.split('-- End function')[0].splitlines();blocks=list(loops(lines)) if name.startswith('Super') else [success(lines)]
        for index,body in enumerate(blocks):
            if not body:continue
            for model in models:rows.append(analyze(model,triple,f'{ordinal}-{name}-{index}',body))
hand=(lab/'tuned.S').read_text()
for ident in (14,15,16):
    tag=f'L_tuned_super_loop_{ident}';body=hand.split(tag+':\n')[1].split('b.lt '+tag)[0]+'b.lt '+tag;rows.append(analyze('apple-m5','aarch64-apple-darwin',f'hand-{ident}',body.splitlines()))
(lab/'raw/portable-mca.json').write_text(json.dumps(rows))
