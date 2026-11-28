use faux_exec::model::Fault;
use faux_exec::number::{Number, NumericOp};
use serde_json::json;
use std::io::{self, Read, Write};

fn main() {
    let mut input=Vec::new();io::stdin().read_to_end(&mut input).unwrap();
    let mut output=io::BufWriter::new(io::stdout().lock());
    for pair in input.chunks_exact(16) {
        let left=i64::from_le_bytes(pair[..8].try_into().unwrap());let right=i64::from_le_bytes(pair[8..].try_into().unwrap());
        for result in [NumericOp::Mul,NumericOp::Div,NumericOp::Rem].map(|op|Number::Fix.binary(op,&json!(left),&json!(right)).map(|value|value.as_i64().unwrap())).into_iter().chain([Ok(Number::sin_turns(left)),Ok(Number::sin_turns(left.wrapping_add(1<<30)))]) {
            let (value,flag):(i64,u64)=match result {Ok(value)=>(value,0),Err(Fault::Overflow)=>(0,1),Err(Fault::DivideZero)=>(0,2),Err(_)=>panic!("意外的数值故障")};
            output.write_all(&value.to_le_bytes()).unwrap();output.write_all(&flag.to_le_bytes()).unwrap();
        }
    }
}
