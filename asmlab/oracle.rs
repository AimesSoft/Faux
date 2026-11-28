use faux_exec::{ir::Program,reference::{FrameMeter,Status}};
use serde_json::{json,Value};
fn main(){
    let args:Vec<_>=std::env::args().collect();
    let src=std::fs::read_to_string(&args[1]).unwrap();
    let (header,body)=src.split_once('\n').unwrap();let original:Value=serde_json::from_str(header).unwrap();
    let mut program:Program=std::fs::read_to_string(&args[2]).unwrap().parse().unwrap();
    let mut previous=0;
    for turn in 0..17 {
        program.config.resources.get_mut("turn").unwrap().1=json!(turn);
        program.config.resources.get_mut("total").unwrap().1=json!(previous);
        let mut state=program.start().unwrap();let mut meter=FrameMeter{budget:100000,fuel:100000};
        let Ok(Status::Done(value))=state.advance_metered(&program,&mut vec![],&mut meter,0).unwrap() else{panic!("裁判未正常结束")};
        previous=value.as_i64().unwrap() as i32;
        let actual=faux_vm::compile_text(&src).unwrap().batch::<true>(turn+1).unwrap().1;
        assert_eq!(actual,previous,"前缀结果不同");println!("{}",json!({"turn":turn,"total":actual}));
    }
    program.config.resources.get_mut("turn").unwrap().1=json!(0);program.config.resources.get_mut("total").unwrap().1=json!(0);
    for (budget,fuel) in [(0,0),(1,0),(2,0),(3,0),(4,0),(5,0),(10000,0),(10000,1),(10000,2),(10000,3),(10000,1535),(510,10000),(511,10000),(512,10000),(513,10000),(514,10000),(585,10000),(1024,10000),(2048,10000)] {
        let mut head=original.clone();head["fuel"]=json!(fuel);head["budget"]=json!(budget);
        let image=faux_vm::compile_text(&format!("{head}\n{body}")).unwrap();
        let actual=image.batch::<true>(1).map(|(_,val,_)|val).map_err(|err|(err.kind,err.frame,err.segment,err.site));
        let mut state=program.start().unwrap();let before=state.clone();let mut meter=FrameMeter{budget,fuel};
        let expected=state.advance_metered(&program,&mut vec![],&mut meter,0).unwrap().map(|status|match status{Status::Done(val)=>val.as_i64().unwrap() as i32,_=>panic!("意外状态")}).map_err(|err|(err.kind,err.frame,err.segment,err.site));
        if expected.is_err(){assert_eq!(before,state,"参考回滚不完整")};assert_eq!(actual,expected,"首错不同：预算 {budget}，燃料 {fuel}");println!("{}",json!({"budget":budget,"fuel":fuel,"outcome":format!("{expected:?}")}));
    }
}
