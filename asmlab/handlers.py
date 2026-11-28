"""计时段中不经过 Python。同一处理段串接，端到端链吞吐不是执行端口延迟。"""
import json,random,subprocess,statistics
from core import generate
from lower import lab
work=lab/'build'; modes=['direct','central','fused','selected']; variants={m:generate(m) for m in modes};tests=[]
def compile_stream(mode,body,*,balance=1000,events=128,name=None):
    image=variants[mode][1];codes={op:im[3][pc] for im in image.values() for pc,_,_,op in im[4]} if mode!='selected' else {}
    stream=[];pool=[]
    for op,args in body:
        vals=[codes[op]]
        for item in args:
            if isinstance(item,tuple):
                if item[0] not in pool:pool.append(item[0]);
                vals.append(pool.index(item[0])*8)
            else:vals.append(item*8)
        stream+=vals+[0]*(4-len(vals))
    tests.append((name or body[0][0],mode,stream,pool,balance,events))
stop=('Exit',[]);ret=('Return',[])
for mode in modes:
    asm,_=variants[mode];(work/f'micro-{mode}.S').write_text(asm+'\n')
for op,args in [('Int',[0,(1,)]),('Field',[0,(0,)]),('Index',[0,0]),('Read',[0,0]),('Write',[0,0]),('Add',[0,0,1]),('FixAdd',[0,0,1]),('Less',[0,0,1]),('MulImm',[0,0,(1,)]),('RemImm',[0,0,(1009,)]),('ToFix',[0,0]),('Quarter',[0,0])]:compile_stream('direct',[(op,args)]*128+[stop])
compile_stream('direct',[('Back',[(0,)])],balance=128)
compile_stream('direct',[('Branch',[0,(4*(i+1),),(4*(i+1),)]) for i in range(30)]+[stop],events=30)
compile_stream('direct',[stop],name='EntryExit',events=1)
for depth in range(4):
    count=128; sub=4*(count+1);body=[('Call',[(sub,)])]*count+[stop];
    for level in range(depth):body+=[('NextFuel',[(sub+8*(level+1),)]),ret]
    body+=[ret];compile_stream('direct',body,name='Links'+str(depth))
for mode in ['direct','central']:
    options=[('Less',[0,0,1]),('Add',[0,0,1]),('Int',[0,(1,)]),('RemImm',[0,0,(1009,)])];rng=random.Random(100)
    for name,body in [('Periodic',options*32),('Shuffled',rng.sample(options*32,128))]:compile_stream(mode,body+[stop],name=name)
compile_stream('fused',[('Step',[0,1,(3*8*256+2*8,) ]),stop],events=128,name='FusedStep')
def array(values):return '{'+','.join(map(str,values or [0]))+'}'
sources=['#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <time.h>\nvoid lab_counts(uint64_t*);\ntypedef unsigned(*Core)(uint64_t*,const uint8_t*,const uint64_t*,uint64_t*,uint64_t*,size_t);',*[f'unsigned lab_{mode}(uint64_t*,const uint8_t*,const uint64_t*,uint64_t*,uint64_t*,size_t);' for mode in modes]]
for index,(_,_,stream,pool,_,_) in enumerate(tests):sources.append(f'static const uint8_t code{index}[]={array(stream)};static const uint64_t pool{index}[]={array(pool)};')
sources.append('struct Case{Core entry;const uint8_t*code;const uint64_t*pool;int budget;}; static struct Case cases[]={'+','.join(f'{{lab_{mode},code{i},pool{i},{balance}}}' for i,(_,mode,_,_,balance,_) in enumerate(tests))+'};');sources.append('''int main(int argc,char**argv){int idx=atoi(argv[1]);struct Case test=cases[idx];uint64_t before[2],after[2],meter[8]={0},cells[32]={0},data[2]={0};unsigned status;lab_counts(before);uint64_t start=clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
for(int i=0;i<40000;i++){cells[0]=0;cells[1]=1;meter[0]=test.budget;meter[1]=1000;if(test.entry==lab_fused){cells[1]=128;cells[2]=1;}status=test.entry(cells,test.code,test.pool,meter,data,2);if(status!=(test.budget==128?2:0))abort();}
uint64_t time=clock_gettime_nsec_np(CLOCK_UPTIME_RAW)-start;lab_counts(after);printf("%llu %llu %llu\\n",time,after[0]-before[0],after[1]-before[1]);}''');
(work/'handlers.c').write_text('\n'.join(sources));subprocess.run(['cc','-O2',work/'handlers.c',lab/'counters.c',*[work/f'micro-{mode}.S' for mode in modes],'-o',work/'handlers'],check=True)
rows=[];order=list(range(len(tests)));rng=random.Random(177)
for trial in range(9):
    rng.shuffle(order)
    for i in order:
        name,mode,_,_,_,n=tests[i];ns,ins,cycles=map(int,subprocess.check_output([work/'handlers',str(i)]).split());rows.append(dict(trial=trial,name=name,mode=mode,n=40000*n,ns=ns,instructions=ins,cycles=cycles))
(lab/'raw/handlers.json').write_text(json.dumps(rows,indent=1))
