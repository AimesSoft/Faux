"""对普通段取无故障出口路径，对超指令逐个建模循环回边。"""
import gzip,json,re,subprocess,sys
from collections import deque
from pathlib import Path

tool=Path('/opt/homebrew/opt/llvm/bin');raw=Path(__file__).resolve().parents[1]/'raw';rows=[]
for arch,folder,triple,models in [('arm64','arm','arm64-apple-darwin',['apple-m5']),('x86_64','win','x86_64-pc-windows-msvc',['raptorlake','znver4','znver5'])]:
    root=Path(sys.argv[1])/folder/'objects'
    for mode in (['proved','threaded'] if arch=='arm64' else ['proved','threaded','early']):
        listing=subprocess.check_output([tool/'llvm-objdump','-d',root/(mode+'.o')]);(raw/f'c29-{arch}-{mode}.dis.gz').write_bytes(gzip.compress(listing))
        text=(root/(mode+'.s')).read_text();chunks=re.split(r'^_?(h\d+_\w+):[^\n]*\n',text,flags=re.M)
        for name,section in zip(chunks[1::2],chunks[2::2]):
            if mode!='proved' and name!=('h14_SuperFields' if mode=='threaded' else 'h9_Exit'):continue
            labels={};code=[]
            for line in section.split('-- End function')[0].splitlines():
                line=re.split(r';' if arch=='arm64' else r'#',line)[0].strip()
                if not line:continue
                if line.endswith(':'):labels[line[:-1]]=len(code);continue
                if line.startswith('.'):continue
                code.append(line.replace('rex64 ',''))
            blocks=[]
            if 'Super' in name:
                for end,line in enumerate(code):
                    dest=line.split()[-1];start=labels.get(dest)
                    if start is not None and start<end and (line.startswith('j') or line.startswith('b.')) and not any(x.startswith(('ret','br\t','jmpq\t*')) for x in code[start:end]):
                        blocks.append((dest,code[start:end+1]))
            else:
                queue=deque([(0,[])]);seen=set()
                while queue:
                    index,path=queue.popleft()
                    if index in seen or index>=len(code):continue
                    seen.add(index);line=code[index];op=line.split()[0];dest=line.split()[-1];path=path+[line]
                    if op=='br' or (op.startswith('jmp') and '*' in line) or (name=='h9_Exit' and op.startswith('ret')):blocks.append(('成功',path));break
                    if op.startswith('ret'):continue
                    if dest in labels:queue.append((labels[dest],path))
                    if op not in ('b','jmp','jmpq'):queue.append((index+1,path))
            assert blocks, (arch,name)
            for block,body in blocks:
                assembly='\n'.join(body)+'\n';symbols=sorted(set(re.findall(r'\.?L(?:BB\w+|tmp\d+)',assembly)));assembly+='\n'.join(symbol+':' for symbol in symbols)+'\n'
                for model in models:
                    proc=subprocess.run([tool/'llvm-mca','-mtriple='+triple,'-mcpu='+model,'-iterations=100','-bottleneck-analysis'],input=assembly,text=True,capture_output=True)
                    if proc.returncode:raise RuntimeError((name,body,proc.stderr))
                    report=proc.stdout;get=lambda key:float(re.search('^'+key+r':\s*([\d.]+)',report,re.M)[1]);rows.append(dict(arch=arch,mode=mode,model=model,handler=name,block=block,ins=len(body),rt=get('Block RThroughput'),cycles100=get('Total Cycles'),body=body,report=report))
(raw/'c29-model.json.gz').write_bytes(gzip.compress(json.dumps(rows).encode()))
