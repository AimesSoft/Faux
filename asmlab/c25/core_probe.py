"""从冻结镜像生成不含系统调用、分配及 CRT 的热入口探针。"""
import sys
from pathlib import Path

lab=Path(__file__).resolve().parents[1];sys.path.insert(0,str(lab));from core import encode
_,images=encode('tuned'); lines=['typedef unsigned long long word; typedef unsigned char byte; extern unsigned lab_proved(word*,const byte*,const word*,word*,word*,__SIZE_TYPE__);']
for index,(case,(unit,cache,pool,stream,sites)) in enumerate(images.items()):
    slots=unit['slots'];initial=dict(one='1',start='seed',temp='3',limiti='64' if case=='array' else '256' if case=='calls' else '512');setup=''.join(f'cells[{slots[key]}]={value};' for key,value in initial.items() if key in slots)
    setup+=''.join(f'meter[{4+pos}]=cells[{slot}];' for pos,slot in enumerate(cache));setup+='block[0]=seed;block[1]=1;' if case=='fields' else ''
    lines += [f'static word run{index}(unsigned count){{',f'static const byte code[]={{{",".join(map(str,stream))}}};static const word pool[]={{{",".join(map(str,pool))}}};', 'word sum=0;for(unsigned turn=0;turn<count;++turn){word seed=turn%17+1,cells[32]={0},block[64]={0},meter[8]={100000,100000,2};',setup,f'if(lab_proved(cells,code,pool,meter,block,{2 if case=="fields" else 64}))return ~0ull;', 'sum+=meter[0]+meter[1]+meter[2]+meter[4]+meter[5]+block[0]+block[1];for(unsigned slot=0;slot<32;++slot)sum+=cells[slot];}return sum;}']
lines.append('word hot(unsigned index,unsigned count){switch(index){'+''.join(f'case {index}:return run{index}(count);' for index in range(len(images)))+'default:return ~0ull;}}')
lines.append('void *memset(void *dest,int value,__SIZE_TYPE__ count){volatile byte *ptr=dest;while(count--)*ptr++=value;return dest;}')
(lab/'build/c25-hot.c').write_text('\n'.join(lines))
