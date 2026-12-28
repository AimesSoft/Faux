use faux_exec::ir::Program;

// Make a branch whose first successor initializes one extra slot. It is
// reachable along both paths, so the join must not assume that slot is live.
fn branch(width: usize) -> String {
    let mut slots = serde_json::json!({"test":{"Value":"bool"}});
    for i in 0..width {
        slots[format!("v{i:04}")] = serde_json::json!({"Value":"i32"});
    }
    let last = format!("v{:04}", width - 1);
    format!(
        r#"{{"session":"join","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{}},"components":{{}},"installed":[],"before_resume":null,"budget":4,"fuel":4}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{slots}}}
main:0 - Const ["test",true]
main:1 - Int ["v0000",1]
main:2 - Branch ["test","pick:0","join:0"]
pick:0 - Int ["{last}",8]
join:0 - Return "{last}""#
    )
}

#[test]
fn merge_preserves_only_common_values_across_word_boundaries() {
    for width in [2, 63, 64, 65, 127, 128, 129, 513] {
        let text = branch(width);
        let program: Program = text.parse().unwrap();
        assert!(program.check().unwrap_err().contains("读取未初始化的槽"));
        let common: Program = text
            .replace(&format!("Return \"v{:04}\"", width - 1), "Return \"v0000\"")
            .parse()
            .unwrap();
        common.check().unwrap();
    }
}

#[test]
fn lookup_preserves_target_spelling_and_reports_unknown_slots() {
    let valid = branch(2).replace("Return \"v0001\"", "Return \"v0000\"");
    valid.parse::<Program>().unwrap().check().unwrap();
    for key in ["join:00", "none:0", "join:1"] {
        let bad: Program = valid
            .replace("\"join:0\"", &format!("\"{key}\""))
            .parse()
            .unwrap();
        assert!(bad.check().unwrap_err().contains("区域内没有目标"));
    }
    let missing: Program = valid
        .replace("Return \"v0000\"", "Return \"absent\"")
        .parse()
        .unwrap();
    assert!(
        missing
            .check()
            .unwrap_err()
            .contains("读取未初始化的槽 absent")
    );
}
