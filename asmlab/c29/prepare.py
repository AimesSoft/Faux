"""从已冻结的实验树生成两份原生构建包，不使用正在变化的 VM。"""
import json, shutil, subprocess, sys
from pathlib import Path
here=Path(__file__).resolve().parent
lab=here.parent
sys.path.insert(0,str(lab))
from portable.emit import source

def replace(path,old,new):
    text=path.read_text();assert text.count(old)==1, '冻结输入不匹配';path.write_text(text.replace(old,new))

arch=sys.argv[1];out=Path(sys.argv[2]).resolve();out.mkdir(parents=True,exist_ok=True)
triple={'arm64':'aarch64-apple-darwin','x86_64':'x86_64-pc-windows-msvc','rosetta':'x86_64-apple-darwin'}[arch];apple=triple.endswith('darwin');isa='arm64' if arch=='arm64' else 'x86_64';tool=Path('/opt/homebrew/opt/llvm/bin')
for part in ('vm','oracle','exec','runtime','inputs'):shutil.copytree(lab/'build'/part,out/part,dirs_exist_ok=True)
for part in ('build_checked.py','gate.py','time_cases.py'):shutil.copy(here/part,out/part)
shutil.copy(lab.parent/'bench/results.json',out/'results.json')
replace(out/'vm/src/machine.rs','    pub fn batch<const FAST:', '''    pub fn c29_unit(&self) -> Result<(i32,u64,u64),Failure> {
        assert!(self.driver().lab.is_some(), "未进入实验核心");
        let mut driver=self.driver();
        let Status::Done(value)=driver.unit::<false,true>()? else {panic!("裁判未结束")};
        Ok((value.as_i64().unwrap() as i32,driver.budget,driver.fuel))
    }
    pub fn batch<const FAST:''')
replace(out/'oracle/src/main.rs','image.batch::<true>(1).map(|(_,val,_)|val)','image.c29_unit()')
replace(out/'oracle/src/main.rs','Status::Done(val)=>val.as_i64().unwrap() as i32','Status::Done(val)=>(val.as_i64().unwrap() as i32,meter.budget,meter.fuel)')
replace(out/'oracle/src/main.rs','(0,0),(1,0)','(100000,100000),(0,0),(1,0)')
(out/'vm/build.rs').write_text('fn main(){let dir=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../objects");println!("cargo:rerun-if-changed={}/'+('liblabcore.a' if apple else 'labcore.lib')+'",dir.display());println!("cargo:rustc-link-search=native={}",dir.display());println!("cargo:rustc-link-lib=static=labcore");}')
table=json.loads((here/'table.json').read_text())[isa]
selected={'proved':None,'threaded':'h14_SuperFields','early':'h9_Exit' if isa=='x86_64' else None,'combined':None,'operand':None}
objects=out/'objects';objects.mkdir(exist_ok=True);files=[]
for mode,handler in selected.items():
    replacements={}
    if handler:
        digest,file,*loop=table[handler];body=(here/file).read_text()
        if loop:body=body.replace('PLATFORM_LOOP',(here/loop[0]).read_text())
        replacements[handler]=(digest,body)
    text=source('proved',replacements).replace('unsigned lab_proved(',f'unsigned lab_{mode}(')
    src=objects/(mode+'.c');src.write_text(text);common=[tool/'clang','-target',triple,'-O3','-Werror','-ffreestanding'];asm=src.with_suffix('.s');obj=src.with_suffix('.o');subprocess.run([*common,'-S',src,'-o',asm],check=True);subprocess.run([tool/'clang','-target',triple,'-c',asm,'-o',obj],check=True);files.append(obj)
if apple:files += [lab/'build/portable'/triple/isa/name for name in (['hand.o'] if isa=='arm64' else [])+['pmu.o','counters.o']]
else:
    stub=objects/'clock.c';stub.write_text('void lab_counts(unsigned long long*out){out[0]=out[1]=0;} void lab_pmu_begin(__SIZE_TYPE__ n){} void lab_pmu_end(void){}');obj=stub.with_suffix('.o');subprocess.run([*common,'-c',stub,'-o',obj],check=True);files.append(obj)
subprocess.run([tool/'llvm-ar','rcs',objects/('liblabcore.a' if apple else 'labcore.lib'),*files],check=True)
(out/'modes.json').write_text(json.dumps({k:v or '生成' for k,v in selected.items() if v or k=='proved'}))
