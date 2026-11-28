use std::{cell::RefCell, collections::VecDeque};
use std::io::{BufRead,Write};

thread_local! {static WORKER: RefCell<Option<(std::process::ChildStdin,std::io::BufReader<std::process::ChildStdout>)>> = RefCell::new(std::env::var("BATCHLAB_WORKER").ok().map(|command| {
    let mut child=std::process::Command::new("sh").args(["-c",&command]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    (child.stdin.take().unwrap(),std::io::BufReader::new(child.stdout.take().unwrap()))
}));}

struct Columns {
    records: Option<VecDeque<Value>>,
    writes: VecDeque<i32>,
}

thread_local! {static COLUMNS: RefCell<Columns> = RefCell::new(Columns {
    records: std::env::var_os("BATCHLAB_COLUMNS").map(|path| {
        std::fs::read_to_string(path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }), writes: VecDeque::new(),
});}

fn start_columns(tag: &str, frame: u64, rows: Vec<Value>) -> Option<Vec<i32>> {
    COLUMNS.with_borrow_mut(|columns| {
        assert!(columns.writes.is_empty(), "上一查询有未提交的行");
        let request = json!([frame,tag,rows]);
        if let Some(result)=WORKER.with_borrow_mut(|worker|worker.as_mut().map(|(input,output)| {
            writeln!(input,"{request}").unwrap();input.flush().unwrap();let mut line=String::new();output.read_line(&mut line).unwrap();
            serde_json::from_str::<Vec<Option<i32>>>(&line).expect("后端未返回结果列")
        })) {assert_eq!(result.len(),request[2].as_array().unwrap().len(),"后端返回的行数不同");return result.into_iter().collect();}
        if let Some(records) = &mut columns.records {
            let record = records.pop_front().expect("缺查询结果");
            assert_eq!(record[0],request,"批入口与实测轨迹不同");
            if std::env::var_os("BATCHLAB_SKIP").is_some() {
                return Some(record[1].as_array().unwrap().iter().map(|v|i32::try_from(v.as_i64().unwrap()).unwrap()).collect());
            }
            let mut total: i32 = 0;
            for item in record[1].as_array().unwrap() {
                let value = i32::try_from(item.as_i64().unwrap()).unwrap();
                if tag == "mend" { columns.writes.push_back(value); }
                else if value != 0 { total=total.checked_add(value).unwrap(); columns.writes.push_back(total); }
            }
        } else { eprintln!("{request}"); }
        None
    })
}

fn frame_value(value: Value) -> Value {
    COLUMNS.with_borrow_mut(|columns| {
        if columns.records.is_none() || std::env::var_os("BATCHLAB_SKIP").is_some() { return value; }
        let result = json!(columns.writes.pop_front().expect("缺行写入"));
        assert_eq!(result,value,"提交前的值与裁判不同");
        result
    })
}

pub fn finish_columns() {
    COLUMNS.with_borrow(|columns| {
        assert!(columns.writes.is_empty() && columns.records.as_ref().is_none_or(VecDeque::is_empty),"查询结果未用完");
    });
}
