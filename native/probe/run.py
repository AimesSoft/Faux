import hashlib
from pathlib import Path
import subprocess

here=Path(__file__).resolve().parent
out=here.parent/'generated/probe'
out.mkdir(exist_ok=True,parents=True)
operations=[line.split() for line in (here/'task.exec').read_text().splitlines()]
literal=int(operations[5][3])
assert operations==[['parent','Call','left','a','arg'],['parent','Call','right','b'],['parent','Add','result','left','right'],['parent','Return','result'],['b','Yield','b.after_yield'],['b','Int','result',str(literal)],['b','Return','result'],['a','Return','arg']], '探针只接受等待子结果的加法'
blocks={'child':'call void @park_child(ptr %logical)',
        'parent':'''%lhs = call i32 @a(ptr %logical)
  call void @save_left(ptr %logical, i32 %lhs)
  %child = call ptr @start_child(ptr %logical)
  call void @set_child(ptr %child)'''}
template=(here/'switched.ll.in').read_text()
ir=(here/'runtime.ll').read_text().replace('CHILD_VALUE',str(literal))+''.join(template.replace('NAME',name).replace('BEFORE',start) for name,start in blocks.items())
schema=hashlib.sha256(('n6.resume.1\0'+'\n'.join(' '.join(row) for row in operations)).encode()).hexdigest()
(out/'probe.ll').write_text(ir)
exe=out/'probe'
subprocess.run(['clang','-O2',f'-DSCHEMA="{schema}"',out/'probe.ll',here/'driver.c','-o',exe],check=True)
def invoke(mode, data=''):
    return subprocess.run([exe,mode],input=data,text=True,capture_output=True)
live=invoke('live'); live.check_returncode(); assert live.stdout=='1 42 1\n'
save=invoke('save'); save.check_returncode(); (out/'logical.save').write_text(save.stdout)
restored=invoke('restore',save.stdout); restored.check_returncode(); assert restored.stdout==live.stdout
assert invoke('restore',save.stdout.replace(schema,'obsolete')).returncode==3
assert invoke('restore',save.stdout.replace('session6','session7')).returncode==3
overflow=invoke('overflow'); overflow.check_returncode(); assert overflow.stdout=='-1 0 1\n'
print('物理恢复、跨进程逻辑恢复、溢出和拒接旧续体通过')
