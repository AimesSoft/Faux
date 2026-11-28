"""将只读 VM 的帧边界接入实验核心，所有生成文件都在实验目录内。"""
import hashlib,shutil,subprocess,os,json,tarfile,sys
from core import generate,variants,followup
from lower import lab,cases,read

work=lab/'build'; vm=work/'vm'; vm.mkdir(exist_ok=True,parents=True)
archive=lab/'raw/dependencies.tgz'; pinned=work/'pinned'
if not archive.exists():
    with tarfile.open(archive,'w:gz') as output:
        for crate in ('vm','exec','runtime'):
            root=lab.parent/crate
            for path in [root/'Cargo.toml',root/'Cargo.lock',*(root/'src').rglob('*.rs'),*(root/'loads').glob('*.exec')]:
                if path.is_file():output.add(path,arcname=str(path.relative_to(lab.parent)))
with tarfile.open(archive) as deps:deps.extractall(pinned,filter='data')
env=dict(os.environ,CARGO_TARGET_DIR='/tmp/asmlab-target'); provenance={}
for crate in ('vm','exec','runtime'):
    src=pinned/crate
    for file in [src/'Cargo.toml',src/'Cargo.lock',*(src/'src').rglob('*.rs')]:
        if not file.exists():continue
        out=work/file.relative_to(pinned);out.parent.mkdir(exist_ok=True,parents=True);shutil.copyfile(file,out);provenance[str(file.relative_to(pinned))]=hashlib.sha256(out.read_bytes()).hexdigest()
def edit(file,old,new):
    path=vm/file;text=path.read_text();assert text.count(old)==1,(file,old);path.write_text(text.replace(old,new))
edit('src/lib.rs','#![forbid(unsafe_code)]','')
def lit(text):return json.dumps(text,ensure_ascii=False)
def arr(items):return '['+','.join(map(str,items))+']'
rs=['use super::*;', 'type Core = unsafe extern "C" fn(*mut u64,*const u8,*const u64,*mut u64,*mut u64,usize)->u32;', '''pub(super) struct Image {core:Core, code:&'static [u8], pool:&'static [u64], fields:&'static [(usize,usize,bool)], cache:&'static [usize], block:Option<usize>, start:usize,end:usize, faults:fn(usize,u32)->(&'static str,u32),reserve:Option<usize>}''']; lookup=[]; guards=[]
for case in cases:
    src=pinned/'vm/loads'/f'{case}.exec'; dest=work/'inputs'/src.name; dest.parent.mkdir(exist_ok=True);shutil.copyfile(src,dest); provenance['vm/loads/'+src.name]=hashlib.sha256(dest.read_bytes()).hexdigest()
    guards.append(f'{lit(case)}=>include_str!("../../inputs/{case}.exec"),')
portable='--portable' in sys.argv
for mode in [*variants,*followup]:
    asm,images=generate(mode);(vm/'src'/f'{mode}.S').write_text(asm+'\n');rs.append(f'core::arch::global_asm!(include_str!("../{mode}.S")); unsafe extern "C" {{ fn lab_{mode}(a:*mut u64,b:*const u8,c:*const u64,d:*mut u64,e:*mut u64,f:usize)->u32; }}')
    for case,(unit,cache,pool,stream,faults) in images.items():
        head=unit['regions']['tick'][0]; regs=sorted(head['slots']); fields=[]
        for reg,cell in unit['slots'].items():
            if '/' not in reg:fields.append(f'({cell},{regs.index(reg)},{str(reg in unit["ptrs"]).lower()})')
        labels=[]
        for offset,site,second,op in faults:
            for phase,(subsite,back) in enumerate(unit.get('subsites',{}).get(offset,[])):
                labels.append(f'({offset},{16+phase*8}..={16+phase*8+7})=>({lit(subsite)},0),' if not back else f'({offset},{16+phase*8+2})=>({lit(back)},0),({offset},{16+phase*8+1})=>({lit(subsite)},0),')
            delta=int(op.startswith(('Call','Next'))); labels.append(f'({offset},5)=>({lit(second)},0),' if second else '');labels.append(f'({offset},_)=>({lit(site)},{delta}),')
        block='None' if not unit['block'] else f'Some({regs.index(unit["block"])})';reserve='None' if mode!='batch' or case not in ('math','fields') else f'Some({unit["slots"]["i"]})'
        lookup.append(f'("{case}","{mode}")=>Some(&Image{{core:lab_{mode},code:&{arr(stream)},pool:&{arr(pool)},fields:&{arr(fields)},block:{block},cache:&{arr(cache)},start:{unit["begin"]},end:{unit["end"]},reserve:{reserve},faults:|pc,k|match(pc,k){{'+''.join(labels)+'_=>unreachable!()}}}),'.replace('}}}),','}}),'))
_,direct=generate('direct'); mapping={op:im[3][pc] for im in direct.values() for pc,_,_,op in im[4]}; order=sorted(mapping,key=mapping.get)
comparison=(lab/'compare.rs').read_text().replace('MATCH_ARMS',''.join(f'{op.upper()}=>state.step::<{op.upper()}>(pc),' for op in order)+'_=>unreachable!()'); comparison+='\n'+'\n'.join(f'const {op.upper()}:u8={mapping[op]};' for op in order)+f'\nconst TABLE:[Handler;{len(order)}]='+arr('tail::<'+op.upper()+'>' for op in order)+';';(vm/'src/machine/compare.rs').write_text(comparison);rs.append('#[path="compare.rs"] mod compare;')
for mode in ('match','tail'):
    lookup.extend([row.replace('"direct"',lit(mode)).replace('core:lab_direct','core:compare::'+mode.upper()) for row in lookup if '"direct"' in row]);
if portable:
    from portable.emit import modes
    rs=[line for line in rs if not line.startswith('core::arch::global_asm!')]
    lookup=[row for row in lookup if ',"tuned")' in row]
    original=list(lookup);lookup=['#[cfg(target_arch="aarch64")] '+row for row in original]
    for name in ('tuned',*modes):
        rs.append(f'unsafe extern "C" {{fn lab_{name}(a:*mut u64,b:*const u8,c:*const u64,d:*mut u64,e:*mut u64,f:usize)->u32;}}')
        if name!='tuned':lookup.extend(row.replace('"tuned"',lit(name)).replace('core:lab_tuned','core:lab_'+name) for row in original)
default='proved' if portable else 'direct'
rs.append('pub(super) fn select(code:&Code)->Option<&\'static Image>{if !code.lab_checked{return None}let mode=std::env::var("ASM_MODE").unwrap_or_else(|_|"'+default+'".into());match(code.cfg.session.as_str(),mode.as_str()){'+''.join(lookup)+'(_,"vm")=>None,_=>panic!("未知实验模式")}}')
rs.append('''impl Image {
    pub(super) fn active(&self,frame:&Frame,code:&Code)->bool{frame.func==code.root && frame.pc==self.start}
    pub(super) fn run(&self,frame:&mut Frame,budget:&mut u64,fuel:&mut u64,serial:&mut u64)->Result<(),(Fault,Site)>{
        let mut cells=[0u64;32]; let mut meter=[*budget,*fuel,*serial,0,0,0,0,0];
        let block=self.block.map(|reg|match frame.regs[reg]{Slot::Block(id)=>id,_=>unreachable!()});
        let (ptr,len)=block.map(|id|{let data=&mut frame.blocks[id];(data.as_mut_ptr(),data.len())}).unwrap_or((std::ptr::null_mut(),0));
        for &(cell,reg,place) in self.fields {cells[cell]=match frame.regs[reg]{Slot::Cell(n)=>n,Slot::Offset(_,n)=>n as u64,Slot::Empty if place=>u64::MAX,Slot::Empty=>0,_=>unreachable!()};}
        for (i,&cell) in self.cache.iter().enumerate(){meter[4+i]=cells[cell];}
        if self.reserve.is_some() && meter[0]>=512 {meter[0]-=512;meter[7]=1;}
        let result=unsafe{(self.core)(cells.as_mut_ptr(),self.code.as_ptr(),self.pool.as_ptr(),meter.as_mut_ptr(),ptr,len)};
        if meter[7]!=0 {meter[0]+=512-cells[self.reserve.unwrap()];}
        *budget=meter[0];*fuel=meter[1];*serial=meter[2];
        if result!=0 {let (key,delta)=(self.faults)(meter[3] as usize,result);let mut site:Site=key.parse().unwrap();site.ordinal+=delta;return Err((match result%8{1=>Fault::Overflow,2|5=>Fault::Abandoned,3=>Fault::FuelExhausted,4=>Fault::InvalidLocation,_=>unreachable!()},site))}
        for (i,&cell) in self.cache.iter().enumerate(){cells[cell]=meter[4+i];}
        for &(cell,reg,place) in self.fields {if place {if cells[cell]!=u64::MAX {frame.regs[reg]=Slot::Offset(block.unwrap(),cells[cell] as usize);}} else {frame.regs[reg]=Slot::Cell(cells[cell]);}}
        frame.pc=self.end;Ok(())
    }
}''')
(vm/'src/machine/lab.rs').write_text('\n'.join(rs));edit('src/machine.rs','mod hot;','mod hot;\nmod lab;');edit('src/machine.rs','hot: hot::Engine,',"hot: hot::Engine,\n    lab: Option<&'static lab::Image>,");edit('src/machine.rs','hot: hot::Engine::new(self),','hot: hot::Engine::new(self),lab:lab::select(self),');edit('src/machine.rs','if FAST && !TRACE && self.hot.active', '''if FAST && !TRACE && let Some(image)=self.lab && image.active(frame,self.code){image.run(frame,&mut self.budget,&mut self.fuel,&mut self.serial).map_err(|(kind,site)|Failure{kind,site,frame:self.frame-1,segment:self.segment})?;continue;}
            if self.lab.is_none() && FAST && !TRACE && self.hot.active''')
edit('src/code.rs','let mut base = String::new();','''let (header,body)=text.split_once('\\n').ok_or("缺执行形头")?;
    let mut input:serde_json::Value=serde_json::from_str(header).map_err(|_|"无效的执行形头")?;
    let expected=match input["session"].as_str().unwrap_or(""){'''+''.join(guards)+'''_=>return Err("未验证的热区".into())};let (header,rest)=expected.split_once('\\n').unwrap();let original:serde_json::Value=serde_json::from_str(header).unwrap();
    for key in ["budget","fuel"]{input[key]=original[key].clone();}if input!=original || body!=rest{return Err("执行形与已验证的实验镜像不同".into())};
    let mut base = String::new();''');(lab/'raw/sources.json').write_text(json.dumps(provenance,indent=2));
edit('src/code.rs','pub(crate) version: u32,','pub(crate) version: u32,\n    #[serde(skip)] pub(crate) lab_checked: bool,');edit('src/code.rs','version: 4,','version: 4,lab_checked:false,');edit('src/code.rs','Ok(code)\n}\nfn compile_base','code.lab_checked=true;Ok(code)\n}\nfn compile_base');edit('src/code.rs','let image: Code = serde_json','let mut image: Code = serde_json');edit('src/code.rs','code.check_stream(&image)?;','code.check_stream(&image)?;image.lab_checked=code.lab_checked;');
subprocess.run(['cc','-O2','-c',lab/'counters.c','-o',work/'counts.o'],check=True);(vm/'build.rs').write_text('fn main(){println!("cargo:rustc-link-arg='+str(work/'counts.o')+'");}')
edit('src/machine.rs','let start = std::time::Instant::now();','unsafe extern "C" {fn lab_counts(out:*mut u64);} let mut first=[0u64;2];let mut last=[0u64;2];unsafe{lab_counts(first.as_mut_ptr())};let start = std::time::Instant::now();');edit('src/machine.rs','Ok((\n            start.elapsed().as_nanos(),','let elapsed=start.elapsed().as_nanos();unsafe{lab_counts(last.as_mut_ptr())};eprintln!("计数 {} {}",last[0]-first[0],last[1]-first[1]);Ok((\n            elapsed,')
if portable:
    from portable.targets import build_objects
    edit('src/machine.rs','unsafe{lab_counts(first.as_mut_ptr())};let start','unsafe extern "C" {fn lab_pmu_begin(count:usize);fn lab_pmu_end();} unsafe{lab_counts(first.as_mut_ptr());lab_pmu_begin(count)};let start')
    edit('src/machine.rs','unsafe{lab_counts(last.as_mut_ptr())}','unsafe{lab_pmu_end();lab_counts(last.as_mut_ptr())}')
    build_objects(work,vm,lab)
else:subprocess.run(['cargo','build','--release','--locked','--offline'],cwd=vm,env=env,check=True)
