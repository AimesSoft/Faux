"""仅停止本次启动的 WPR 实例。目标固定到一个 P 核以避免迁移。"""
import ctypes,json,os,random,subprocess,sys
from pathlib import Path

root=Path(__file__).resolve().parent
home=Path(os.environ['C25_WIN']);wpr='wpr.exe';instance=['-instancename','FauxC25'];cases='math calls fields array patch0 patch1 patch3'.split();random.Random(int(os.environ.get('C25_SEED','253'))).shuffle(cases)
assert ctypes.windll.kernel32.SetProcessAffinityMask(ctypes.c_void_p(-1),1)
checks=json.loads((home/'results.json').read_text())['checks']
for case in cases:
    profile=sys.argv[1] if len(sys.argv)>1 else 'slots';trace=root/(profile+'-'+case+'.etl');assert not trace.exists(),'不覆盖现有轨迹'
    subprocess.run([wpr,'-start',str(root/(profile+'.wprp'))+'!C25',*instance],check=True)
    try:
        proc=subprocess.Popen([home/'target/release/faux-vm.exe',home/'inputs'/f'{case}.exec','204000'],env=dict(os.environ,ASM_MODE='proved'),stdout=subprocess.PIPE);text,_=proc.communicate(); assert proc.returncode==0
        row=json.loads(text);assert row['total']==checks[case][-1]*12000%1000003
        (root/(profile+'-'+case+'.json')).write_text(json.dumps({**row,'pid':proc.pid,'case':case,'count':204000}))
    finally:subprocess.run([wpr,'-stop',trace,'-skipPdbGen',*instance],check=True)
