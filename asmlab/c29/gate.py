"""构建命令的验收阶段，未通过时不得启动计时。"""
import hashlib,json,os,subprocess,sys
from pathlib import Path
root=Path(__file__).resolve().parent
def digest(file):return hashlib.sha256(file.read_bytes()).hexdigest()
def signature(directory):
    suffix='.exe' if os.name=='nt' else ''
    return {name:digest(directory/(name+suffix)) for name in ('faux-vm','lab-check')}
if __name__=='__main__':
    directory=Path(sys.argv[1]).resolve();receipt=root/'verified.json';receipt.unlink(missing_ok=True)
    base={};rows=[]
    for mode in json.loads((root/'modes.json').read_text()):
        for case in 'math calls fields array patch0 patch1 patch3'.split():
            cmd=[directory/('lab-check.exe' if os.name=='nt' else 'lab-check'),root/'inputs'/f'{case}.exec',root/'inputs'/f'{case}.canon']
            result=subprocess.run(cmd,env=dict(os.environ,ASM_MODE=mode),capture_output=True)
            if result.returncode:
                sys.stderr.buffer.write(result.stderr)
                raise SystemExit(f'构建裁判拒绝：{case}，{mode}')
            parsed=result.stdout.splitlines()
            if len(parsed)!=37 or parsed!=base.setdefault(case,parsed):raise SystemExit(f'裁判输出不同：{case}，{mode}')
            rows.append([case,mode,len(parsed)])
    receipt.write_text(json.dumps(dict(binary=signature(directory),rows=rows)));print(receipt.read_text())
