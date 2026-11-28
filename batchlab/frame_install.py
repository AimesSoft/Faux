"""仅向临时执行器装入回注探针；位点选择用于测试，不参与效果推导。"""
import sys
from pathlib import Path

base=Path(sys.argv[1]).resolve();assert base.is_relative_to(Path('/tmp').resolve())
path=base/'exec/src/reference.rs';text=path.read_text();anchor='let step = &region.steps[pc];';assert text.count(anchor)==1
probe='''
            let active = match (frame.region.as_str(), &step.op) {
                ("buggy::count_up", OpenEntities(..)) => Some(("calm","Ray")),
                ("buggy::count_up", OpenQuery(..)) => Some(("motes","Mote")),
                ("tidegarden.weather::mend", OpenEntities(..)) => Some(("mend","Reef")),
                ("tidegarden.weather::shelter_at", OpenEntities(..)) => Some(("shelter","Reef")),
                _=>None,
            };
            if let Some((tag,component))=active && std::env::var("BATCHLAB_SITE").ok().is_none_or(|site|site==step.site.to_string()) {
                let key=format!("tidegarden.model::{component}");
                let defs=region.steps.iter().find_map(|step|match &step.op {RegistryLookup(_,_,rows)=>Some(rows),_=>None});
                let mut rows=vec![];let mut ids=vec![];
                for (id,components) in state.world.entity_snapshot(){
                    let Some(row)=components.get(&key) else {continue};
                    ids.push(id);
                    rows.push(match tag {
                        "calm"=>json!([i32::from(row["mood"].get("Flee").is_none()),0]),
                        "motes"=>json!([0,0]),
                        "mend"=>json!([row["durability"],defs.unwrap()[row["kind"].as_str().unwrap()]["durability"]]),
                        "shelter"=>{let Operand::Data(cell)=&frame.slots["cell"] else {unreachable!()};
                            let def=&defs.unwrap()[row["kind"].as_str().unwrap()];
                            json!([row["cell"]["x"],row["cell"]["y"],cell["x"],cell["y"],if def["role"]["$tag"]==3 {def["radius"].as_i64().unwrap()}else{-1},def["power"]])},
                        _=>unreachable!(),
                    });
                }
                let count=rows.len() as u64;
                let distance_calls=if tag=="shelter" { rows.iter().filter(|row|row[4].as_i64().unwrap()>=0).count() as u64 }else{0};
                if let Some(values)=start_columns(tag,state.frame,rows){
                    let header=region.steps[pc+1].site.to_string();
                    let end=region.steps.iter().rposition(|step|matches!(&step.op,Back(target) if target==&header)).unwrap();
                    let call_sites=region.steps[pc..=end].iter().filter(|step|matches!(step.op,Call(..))).count() as u64;
                    let calls=distance_calls+(call_sites-u64::from(tag=="shelter"))*count;
                    let cost=count+calls+2*distance_calls+if tag=="mend" {count}else{0};
                    let fuel=if frame.owner.is_some(){cost}else{0};
                    if self.budget>=cost && self.fuel>=fuel && (tag=="mend" || values.iter().copied().try_fold(0i32,i32::checked_add).is_some()) {
                    self.budget-=cost;self.fuel-=fuel;state.serial+=calls;
                    if tag=="mend" {
                        for (id,value) in ids.into_iter().zip(values){
                            let root=state.world.component(id,&key).unwrap();
                            let place=state.world.project(Place{root,path:vec![]},Projection::Field("durability".into())).unwrap();
                            state.world.write(&place,"i32",&json!(value),&self.program.config).unwrap();
                        }
                    }else{
                        let slot=region.steps[pc..=end].iter().find_map(|step|match &step.op {Write(dst,_)=>Some(dst),_=>None}).unwrap();
                        let Operand::Place(place)=&frame.slots[slot] else {unreachable!()};
                        let total=values.into_iter().try_fold(0i32,i32::checked_add).unwrap();
                        state.world.write(place,"i32",&json!(total),&self.program.config).unwrap();
                    }
                    if std::env::var_os("BATCHLAB_AUDIT").is_some(){eprintln!("提交 {tag} {count} {cost} {fuel}");}
                    frame.point=region.steps[end+1].site.clone();continue;
                    }else if std::env::var_os("BATCHLAB_AUDIT").is_some(){eprintln!("重放 {tag} {count}");
                    }
                }
            }
'''
anchor2='.write(&place(dst), data(ty(src)), &val(src), cfg)?;';assert text.count(anchor2)==1
replace='''.write(&place(dst), data(ty(src)), &match (frame.region.as_str(),dst.as_str()) {
                            ("buggy::count_up","%1"|"%36") | ("tidegarden.weather::shelter_at","%2") | ("tidegarden.weather::mend","%41")=>frame_value(val(src)),_=>val(src),}, cfg)?;'''
path.write_text(text.replace(anchor,anchor+probe).replace(anchor2,replace)+(Path(__file__).with_name('frame_columns.rs')).read_text())
path=base/'pipeline/src/main.rs';text=path.read_text();anchor='Ok(()) => std::process::ExitCode::SUCCESS,';assert text.count(anchor)==1
path.write_text(text.replace(anchor,'Ok(()) => { faux_exec::reference::finish_columns(); std::process::ExitCode::SUCCESS },'))
