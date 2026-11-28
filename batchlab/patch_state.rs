use faux_exec::ir::Program;
use faux_exec::model::{Place,Root};
use faux_exec::reference::FrameMeter;
use serde_json::{Value,json};

fn main() -> Result<(),String> {
    let path=std::env::args().nth(1).ok_or("缺执行形文件")?;
    let program:Program=std::fs::read_to_string(path).map_err(|error|error.to_string())?.parse()?;
    let mut state=program.start()?;
    let mut meter=FrameMeter{budget:program.config.budget,fuel:program.config.fuel};
    let mut trace=vec![];
    let status=match state.advance_metered(&program,&mut trace,&mut meter,0)? {
        Ok(status)=>json!({"ok":format!("{status:?}")}),
        Err(fault)=>json!({"kind":format!("{:?}",fault.kind),"frame":fault.frame,"segment":fault.segment,"semanticSite":fault.site}),
    };
    let resources=program.config.resources.keys().filter(|key|!key.starts_with("$literal:")).map(|key|{
        (key.clone(),state.world.read(&Place{root:Root::Resource(key.clone()),path:vec![]}).unwrap())
    }).collect::<serde_json::Map<String,Value>>();
    println!("{}",json!({"status":status,"budget":meter.budget,"fuel":meter.fuel,"frame":state.frame,"task":state.task,"entities":state.world.entity_snapshot(),"resources":resources}));Ok(())
}
