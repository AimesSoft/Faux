//! 未优化字节码上的故障种类与位点必须与参考执行器逐项一致：
//! 映射缺键、数组越界、已移除条目上的位置失效、重复移除等。

use faux_exec::{
    ir::Program,
    reference::{ExecutionFault, FrameMeter, Session},
};
use faux_vm::{Failure, compile};

type Fault = (faux_exec::model::Fault, u64, u64, String);

fn vm_fault(failure: &Failure) -> Fault {
    (failure.kind, failure.frame, failure.segment, failure.site.to_string())
}

fn exec_fault(fault: &ExecutionFault) -> Fault {
    (fault.kind, fault.frame, fault.segment, fault.site.to_string())
}

const HEAD: &str = r#"{"session":"kinds","entry":"main","layouts":{"i32":"I32","bool":"Bool","Table":{"Map":"i32"},"Ints":{"Array":"i32"}},"resources":{"table":["Table",{"1":4}],"items":["Ints",[2,3]]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"table":{"Inout":"Table"},"items":{"Inout":"Ints"},"entry":{"Inout":"i32"},"key":{"Value":"i32"},"value":{"Value":"i32"},"seen":{"Value":"i32"}},"owner":null,"lower":null}
"#;

/// 逐帧对照：每个帧上两边的结果（含故障种类、帧、段、位点）必须相等，并返回第一个故障的种类。
fn compare(body: &str, frames: usize) -> Option<faux_exec::model::Fault> {
    let program: Program = format!("{HEAD}{body}").parse().unwrap();
    let meter = || FrameMeter { budget: program.config.budget, fuel: program.config.fuel };
    let systems = [program.config.entry.clone()];
    let code = compile(&program).unwrap();
    let mut first = None;
    for traced in [true, false] {
        let mut simulation = code.simulation();
        let mut reference = Session::new(&program).unwrap();
        for frame in 0..frames {
            let actual = if traced {
                simulation.step::<true>(&systems, vec![], meter())
            } else {
                simulation.step::<false>(&systems, vec![], meter())
            }
            .unwrap()
            .map_err(|failure| vm_fault(&failure));
            let expected = reference.step(&systems, vec![], meter()).unwrap().map_err(|fault| exec_fault(&fault));
            assert_eq!(actual, expected, "trace={traced} 第 {frame} 帧");
            if let (Err(fault), None) = (&actual, first) {
                first = Some(fault.0);
            }
        }
    }
    first
}

#[test]
fn missing_map_key_on_first_frame() {
    let kind = compare(
        r#"
open:0 - Resource ["table","table"]
open:1 - Int ["key",7]
open:2 ! Key ["entry","table","key"]
open:3 - Return "key"
"#,
        2,
    );
    assert_eq!(kind, Some(faux_exec::model::Fault::MissingKey));
}

#[test]
fn map_key_removed_by_an_earlier_frame() {
    let kind = compare(
        r#"
open:0 - Resource ["table","table"]
open:1 - Int ["key",1]
open:2 ! Key ["entry","table","key"]
open:3 ! Read ["seen","entry"]
open:4 ! Remove ["table","key"]
open:5 - Return "seen"
"#,
        3,
    );
    assert_eq!(kind, Some(faux_exec::model::Fault::MissingKey));
}

#[test]
fn stale_entry_after_remove_is_invalid_location() {
    let kind = compare(
        r#"
open:0 - Resource ["table","table"]
open:1 - Int ["key",1]
open:2 ! Key ["entry","table","key"]
open:3 ! Remove ["table","key"]
open:4 ! Read ["seen","entry"]
open:5 - Return "seen"
"#,
        2,
    );
    assert_eq!(kind, Some(faux_exec::model::Fault::InvalidLocation));
}

#[test]
fn removing_an_absent_key() {
    compare(
        r#"
open:0 - Resource ["table","table"]
open:1 - Int ["key",9]
open:2 ! Remove ["table","key"]
open:3 - Return "key"
"#,
        2,
    );
}

#[test]
fn array_index_out_of_bounds() {
    let kind = compare(
        r#"
open:0 - Resource ["items","items"]
open:1 - Int ["key",5]
open:2 ! Index ["entry","items","key"]
open:3 - Return "key"
"#,
        2,
    );
    assert_eq!(kind, Some(faux_exec::model::Fault::OutOfBounds));
}

#[test]
fn negative_array_index() {
    let kind = compare(
        r#"
open:0 - Resource ["items","items"]
open:1 - Int ["key",-1]
open:2 ! Index ["entry","items","key"]
open:3 - Return "key"
"#,
        2,
    );
    assert_eq!(kind, Some(faux_exec::model::Fault::OutOfBounds));
}
