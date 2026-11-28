"""直接从热区入口注入边界格值，裁判仍从完整执行形的根开始。"""
import ctypes as ct,json,os,subprocess,sys,platform
from core import generate,followup
from lower import lab
work=lab/'build';crate=work/'oracle';ref=crate/'src/bin/edge.rs';ref.parent.mkdir(exist_ok=True);ref.write_text('''use faux_exec::{ir::Program,reference::FrameMeter};fn main(){let text=std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();let program:Program=text.parse().unwrap();let mut state=program.start().unwrap();let fail=state.advance_metered(&program,&mut vec![],&mut FrameMeter{budget:program.config.budget,fuel:program.config.fuel},0).unwrap().unwrap_err();println!("{}",serde_json::json!([fail.kind,fail.frame,fail.segment,fail.site.to_string()]));}''');subprocess.run(['cargo','build','--bin','edge','--offline','--release'],cwd=crate,env=dict(os.environ,CARGO_TARGET_DIR='/tmp/asmlab-target'),check=True)
variants=['selected',*followup]
portable='--portable' in sys.argv;arch=platform.machine();lib=work/f'edge-{arch}.dylib'
if portable:
    from portable.emit import modes
    variants=modes;triple=('aarch64' if arch=='arm64' else arch)+'-apple-darwin';sources=[work/'portable'/triple/arch/(mode+'.o') for mode in variants]
else:sources=[work/'vm/src'/f'{mode}.S' for mode in variants]
subprocess.run(['cc','-arch',arch,'-dynamiclib',*sources,'-o',lib],check=True);library=ct.CDLL(str(lib));rows=[]
for case,inject,empty,budget,fuel in [('math',{'start':2**31-1},False,100000,10),('math',{'start':(2**31-1)//17,'temp':12},False,100000,10),('math',{'a':2**63-1},False,1,0),('array',{},True,1,0),('array',{'start':2**31-1},False,10,0),('array',{'start':((2**31-1)//3)+1},False,65,0),('array',{'start':-(2**31)},False,65,0),('fields',{},False,1,0),('fields',{'left':2**31-1},False,1,0),('fields',{'left':1007,'i':2**31-2,'limiti':2**31-1},False,1,0),('calls',{'start':2**31-1},False,10,10),('patch3',{'start':2**31-1},False,10,3),('patch3',{'start':2**31-1},False,10,2),('patch3',{'start':2**31-1},False,3,0)]:
    source=(work/'inputs'/f'{case}.canon').read_text().splitlines();cfg=json.loads(source[0]);cfg.update(budget=budget,fuel=fuel)
    if empty:cfg['resources']['cells'][1]=[]
    code=[]
    for key,value in inject.items():
        if key=='left':
            index=next(i for i,line in enumerate(source) if ' - PackRecord ' in line)
            source[index:index]=['$left:0 - Int '+json.dumps(['start',value])]
            continue
        if key=='a':
            cfg['resources']['seedfix']=['fix',value];index=next(i for i,line in enumerate(source) if line.startswith('region tick '));head=json.loads(source[index].split(' ',2)[2]);head['slots']['$seed']={'Inout':'fix'};source[index]='region tick '+json.dumps(head);code+=['$seed:0 - Resource ["$seed","seedfix"]','$seed:1 ! Read ["a","$seed"]']
        else:code.append(f'$inject_{key}:0 - Int '+json.dumps([key,value]))
    index=next(i for i,line in enumerate(source) if ' - Less ' in line);source[index:index]=code;source[0]=json.dumps(cfg);path=work/'edge.exec';path.write_text('\n'.join(source));expected=json.loads(subprocess.check_output(['/tmp/asmlab-target/release/edge',path]))
    for mode in variants:
        _,images=generate('tuned' if portable else mode);unit,cache,pool,stream,sites=images[case];cells=(ct.c_uint64*32)();initial=dict(one=1,start=1,temp=3,limiti=64 if case=='array' else 256 if case=='calls' else 512,**{});initial.update(inject)
        for key,val in initial.items():
            if key in unit['slots']:cells[unit['slots'][key]]=val
        meter=(ct.c_uint64*8)(budget-1,fuel,2,0,0,0,0,0)
        for index,cell in enumerate(cache):meter[4+index]=cells[cell]
        func=getattr(library,'lab_'+mode);func.argtypes=[ct.POINTER(ct.c_uint64),ct.POINTER(ct.c_uint8),ct.POINTER(ct.c_uint64),ct.POINTER(ct.c_uint64),ct.POINTER(ct.c_uint64),ct.c_size_t];block=(ct.c_uint64*64)(inject.get('left',1),1) if case=='fields' else (ct.c_uint64*64)();kind=func(cells,(ct.c_uint8*len(stream))(*stream),(ct.c_uint64*len(pool))(*pool),meter,block,0 if empty else 64);site,second,op=next((s,t,o) for off,s,t,o in sites if off==meter[3]);node,phase=site.rsplit(':',1)
        point=second if kind==5 else node+':'+str(int(phase)+int(op.startswith(('Call','Next'))))
        if kind>=16:
            subsite,back=unit['subsites'][meter[3]][(kind-16)//8];point=back if kind%8==2 else subsite
        actual=[['','Overflow','Abandoned','FuelExhausted','InvalidLocation','Abandoned'][kind%8],0,0,point];assert actual==expected,(case,mode,actual,expected);rows.append(dict(case=case,mode=mode,inject=inject,budget=budget,fuel=fuel,empty=empty,actual=actual))
(lab/'raw'/(f'portable-edges-{arch}.json' if portable else 'edges-rerun.json')).write_text(json.dumps(rows,ensure_ascii=False,indent=1))
