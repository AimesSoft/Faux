"""权限探针与同址存取的串行依赖链；不设置系统级计数器。"""
import ctypes, os, json, subprocess, sys, platform, random
from pathlib import Path
lab=Path(__file__).resolve().parent;work=lab/'build'
if sys.argv[1:] == ['kperf']:
    lib=ctypes.CDLL('/System/Library/PrivateFrameworks/kperf.framework/kperf',use_errno=True)
    values=(ctypes.c_uint64*32)();print('counting',lib.kpc_get_counting(),'errno',ctypes.get_errno());print('fixed',lib.kpc_get_thread_counters(0,32,values),'errno',ctypes.get_errno(),list(values)[:4]);sys.exit()
def shell(cmd):
    result=subprocess.run(cmd,capture_output=True,text=True);return [result.returncode,(result.stdout+result.stderr)[:3000]]
info={key:shell(cmd) for key,cmd in dict(kperf=[sys.executable,__file__,'kperf'],templates=['xcrun','xctrace','list','templates'],mca=['xcrun','-f','llvm-mca'],cpu=['system_profiler','SPHardwareDataType'],rust=['rustc','-Vv'],lua=['luajit','-v']).items()};info['cpu'][1]='\n'.join(line for line in info['cpu'][1].splitlines() if 'Chip:' in line or 'Model Identifier:' in line or 'Cores:' in line);info['uname']=platform.platform()
asm=[];tests={'register':'add x1,x1,#1','forward':'str x1,[x2]\nldr x1,[x2]\nadd x1,x1,#1','loadchain':'ldr x2,[x2]','mul':'smull x1,w1,w3','divide':'sdiv w1,w1,w3','take':'cmp x1,#1\ncsel x1,x1,x3,eq','fix':'adds x1,x1,x3\nb.vs 2f','rem':'sdiv w4,w1,w3\nmsub w1,w4,w3,w1','decode':'ubfx x1,x1,#8,#8','indirect':'adr x3,3f\nbr x3\n3:'}
for name,body in tests.items():asm.append(f'.text\n.p2align 4\n.globl _{name}\n_{name}:\nmov x3,#17\n1:\n'+(body+'\n')*32+'subs x0,x0,#1\nb.ne 1b\nmov x0,x1\nret\n2: brk #0')
(work/'probe.S').write_text('\n'.join(asm)+'\n');(work/'probe.c').write_text('#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\nvoid lab_counts(uint64_t*);\n'+''.join(f'uint64_t {name if name!="register" else "regcase"}(uint64_t,uint64_t,void*) __asm__("_{name}");\n' if name not in ('div','register') else 'uint64_t regcase(uint64_t,uint64_t,void*) __asm__("_register");\n' for name in tests)+'int main(int argc,char **argv){uint64_t counts[2],end[2];void *cell=&cell;uint64_t result=0;lab_counts(counts);'+''.join(f'if(!strcmp(argv[1],"{name}")) result={name if name!="register" else "regcase"}(1000000,1,&cell);' for name in tests)+'lab_counts(end);printf("%llu %llu %llu\\n",end[0]-counts[0],end[1]-counts[1],result);}')
subprocess.run(['cc','-O2',work/'probe.c',work/'probe.S',lab/'counters.c','-o',work/'probe'],check=True);rows=[];rng=random.Random(1001)
for trial in range(9):
    names=list(tests);rng.shuffle(names)
    for name in names:
        inst,cycles,value=map(int,subprocess.check_output([work/'probe',name]).split());rows.append(dict(trial=trial,test=name,instructions=inst,cycles=cycles,value=value))
(lab/'raw/probe.json').write_text(json.dumps(dict(info=info,iterations=32000000,rows=rows),indent=1))
