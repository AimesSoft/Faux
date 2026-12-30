use faux::{SourceFile, build, emit_artifacts, run::Session};
use faux_pipeline::{evolution::Revision, release::Release};
use serde_json::json;

fn input(body: &str) -> [SourceFile; 1] {
    [SourceFile {
        text: format!(
            "module jobs : sim
             unique struct Claim {{ n:i32 }}
             extern fn monitor<T>(value:T)
             extern fn sink<T>(value:own T)
             {body}"
        ),
        path: "jobs.fox".into(),
        is_mod: false,
    }]
}

fn rejects(files: &[SourceFile], reason: &str) {
    let errors = build(files).err().unwrap().join("\n");
    assert!(errors.contains(reason), "{errors}");
    let errors = Release::compile(files).err().unwrap();
    assert!(errors.contains(reason), "{errors}");
}

#[test]
fn generic_reads_and_results_are_checked_on_each_concrete_instance() {
    for (body, reason) in [
        (
            "fn copy<T>(value:own T) { monitor(value); monitor(value) }
          fn root() { let item = Claim { n:17 }; copy(move item) }",
            "不能复制",
        ),
        (
            "fn capture<T>(value:own T) { let f=fn(){ let local = value }; f() }
          fn root(item:own Claim) { capture(move item) }",
            "不能复制",
        ),
        (
            "fn copy<T>(values:ref [T]) { monitor(values[0]) }
          fn root(items:own [Claim]) { copy(&items) }",
            "不能复制",
        ),
        (
            "fn copy<T>(v:own T) { monitor(v) }
          fn relay<T>(v:own T) { copy(move v) }
          fn root(items:own Map<i32,[Claim]>) { relay(move items) }",
            "不能复制",
        ),
        (
            "fn copy<T>(v:own T) { monitor(v) }
          enum Delivery { Empty, Ticket(Claim) }
          fn root(items:own Delivery) { copy(move items) }",
            "不能复制",
        ),
        (
            "fn bounce<T>(value:own T)->T { value }
          fn root(item:own Claim) { sink(move bounce(move item)) }",
            "不能返回",
        ),
    ] {
        let files = input(body);
        rejects(&files, reason);
        // 旧制品没有语法图，也可能没有对泛型实参的 Copy 记录。
        let mut modules = emit_artifacts(&files).unwrap();
        for decl in &mut modules[0].decls {
            decl.extern_record = None;
        }
        let error = Revision::from_modules(modules, 1)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains(reason), "{body}: {error}");
    }
}

#[test]
fn generic_transfer_and_ordinary_copies_still_work_after_rejected_edit() {
    let files = input(
        "fn forward<T>(value:own T) { sink(move value) }
         fn copy<T>(value:T) { monitor(value); monitor(value) }
         fn root() { let item = Claim { n:17 }; forward(move item); copy(9) }",
    );
    let mut source = Session::new(build(&files).unwrap().code, &[]).unwrap();
    source.call("jobs.root", vec![]).unwrap();
    assert_eq!(source.host_requests.len(), 3);
    let base = Release::compile(&files).unwrap();
    let base = Release::decode(&base.encode().unwrap()).unwrap();
    let edit = json!([{"revise":"jobs::forward", "body":"{ monitor(value); monitor(value) }"}]);
    let failure = base.edit(&edit).err().unwrap();
    assert!(failure.contains("不能复制"), "{failure}");
    let mut instance = base.instantiate().unwrap();
    instance.invoke("jobs::root", &[]).unwrap();
    let requests = instance.take_host_requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].call, "jobs::sink");
    assert_eq!(requests[0].args, [json!({"n":17})]);
    for request in &requests[1..] {
        assert_eq!(request.call, "jobs::monitor");
        assert_eq!(request.args, [json!(9)]);
    }
}

#[test]
fn copying_a_recursive_sum_or_a_method_receiver_checks_the_payload() {
    rejects(
        &input(
            "enum Outer { Empty, Item(Inner) }
         enum Inner { Back(Outer), Ticket(Claim) }
         fn root(item:own Outer) { monitor(item) }",
        ),
        "不能复制",
    );
    rejects(
        &input(
            "fn Claim.read(self:Claim)->i32 { self.n }
         fn root(item:own Claim)->i32 { item.read() }",
        ),
        "不能按值复制",
    );
    let plain = input(
        "enum Outer { Empty, Item(Inner) }
         enum Inner { Back(Outer), Ticket(i32) }
         fn root(item:own Outer) { monitor(item) }",
    );
    build(&plain).unwrap();
    Revision::from_modules(emit_artifacts(&plain).unwrap(), 1).unwrap();
}

#[test]
fn owned_calls_only_consume_whole_live_slots_and_leave_no_aliases() {
    for (decl, body, reason) in [
        (
            "fn relay<T>(v:ref T) { sink(move v) }",
            "relay(&item)",
            "不能移交借入",
        ),
        (
            "fn relay(v:inout Claim) { sink(move v) }",
            "relay(&item)",
            "不能移交借入",
        ),
        (
            "fn take(xs:own [Claim]) { sink(move xs[0]) }",
            "",
            "只能移交整个自有槽",
        ),
        ("", "alias other = item; sink(move other)", "不能移交借入"),
        (
            "",
            "alias other = item; alias n = other.n; sink(move item); monitor(n)",
            "已经用 `move`",
        ),
        (
            "",
            "sink(move (#ticket item)); monitor(item.n)",
            "已经用 `move`",
        ),
        ("", "item.consume(); item.consume()", "已经用 `move`"),
        (
            "",
            "if item.n == 0 { item.consume() }; monitor(item.n)",
            "已经用 `move`",
        ),
        ("", "while item.n > 0 { item.consume() }", "循环里不能交出"),
        (
            "fn both(n:ref i32,v:own Claim){}",
            "both(&item.n,move item)",
            "仍在借用",
        ),
        (
            "fn both(n:ref i32,v:i32){}; fn take(v:own Claim)->i32{v.n}",
            "alias a = item; both(&a.n,take(move item))",
            "仍在借用",
        ),
        (
            "fn Claim.both(self:ref Claim, v:own Claim){}",
            "item.both(move item)",
            "仍在借用",
        ),
    ] {
        rejects(
            &input(&format!(
                "fn Claim.consume(self:own Claim) {{ sink(move self) }}
                                  {decl}
                                  fn root() {{ var item=Claim {{ n:17 }}; {body} }}"
            )),
            reason,
        );
    }
}

#[test]
fn temporary_borrows_end_before_a_later_transfer() {
    let files = input(
        "fn Claim.read(self:ref Claim)->i32 { self.n }
         fn Claim.consume(self:own Claim) { sink(move self) }
         fn root()->i32 {
             var item=Claim { n:17 }
             alias other = item
             let sum = other.read() + item.read()
             item.consume()
             sum
         }",
    );
    let mut source = Session::new(build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        source.call("jobs.root", vec![]).unwrap(),
        faux::code::Value::Int(34)
    );
    assert_eq!(source.host_requests.len(), 1);
    let base = Release::compile(&files).unwrap();
    let mut instance = base.instantiate().unwrap();
    assert_eq!(instance.invoke("jobs::root", &[]).unwrap(), 34);
    let requests = instance.take_host_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].args, [json!({"n":17})]);
}

#[test]
fn older_modules_cannot_consume_the_same_method_receiver_twice() {
    use faux::core::Op;
    let mut modules = emit_artifacts(&input(
        "fn Claim.consume(self:own Claim) { sink(move self) }
         fn root(first:own Claim, second:own Claim) { first.consume(); second.consume() }",
    ))
    .unwrap();
    Revision::from_modules(modules.clone(), 1).unwrap();
    // 早期的 own self 检查允许第二个接收者再次指向 first。
    let root = modules[0]
        .decls
        .iter_mut()
        .find(|decl| decl.id.name == "root")
        .unwrap();
    let body = root.body.as_mut().unwrap();
    let slot = body
        .nodes
        .iter_mut()
        .find_map(|node| match &mut node.op {
            Op::LocalPos { slot } if slot == "second" => Some(slot),
            _ => None,
        })
        .unwrap();
    *slot = "first".into();
    let error = Revision::from_modules(modules, 1)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("读取未初始化的槽"), "{error}");
}

#[test]
fn specializing_a_type_parameter_preserves_collection_transfer_rules() {
    for ty in ["[i32]", "Map<i32,i32>", "OrderedMap<i32,i32>", "Set<i32>"] {
        for (template, call, reason) in [
            (
                "fn pass<T>(x:T) { sink(move x) }",
                "pass(items)",
                "自有集合槽",
            ),
            (
                "fn pass<T>(x:own T) { let copy=x; sink(move copy) }",
                "pass(move items)",
                "自有集合槽",
            ),
            (
                "fn pass<T>(x:T) { var tmp=x; sink(move tmp) }",
                "pass(items)",
                "独立的集合",
            ),
            (
                "fn pass<T>(x:T) { var tmp=if true { x } else { x }; sink(move tmp) }",
                "pass(items)",
                "独立的集合",
            ),
            (
                "fn pass<T>(x:T)->T { x }",
                "monitor(pass(items))",
                "独立的集合",
            ),
            (
                "fn pass<T>(x:own T) { let view=x; sink(move x); monitor(view) }",
                "pass(move items)",
                "共享的集合来源",
            ),
            (
                "fn consume<T>(x:own T,y:own T){}; fn pass<T>(x:own T,y:own T) { let view=x; consume(move x,move y); monitor(view) }",
                "pass(move items,move second)",
                "共享的集合来源",
            ),
            (
                "fn change<T>(x:inout T){}; fn pass<T>(x:own T) { let view=x; change(&x); monitor(view) }",
                "pass(move items)",
                "共享的集合来源",
            ),
            (
                "fn pass<T>(x:own T) { alias a=x; let view=a; sink(move x); monitor(view) }",
                "pass(move items)",
                "共享的集合来源",
            ),
            (
                "fn change<T>(x:inout T){}; fn pass<T>(x:own T) { alias a=x; let view=x; change(&a); monitor(view) }",
                "pass(move items)",
                "共享的集合来源",
            ),
        ] {
            let files = input(&format!(
                "{template}\nfn root(items:own {ty}, second:own {ty}) {{ {call} }}"
            ));
            rejects(&files, reason);
            let modules = emit_artifacts(&files).unwrap();
            let error = Revision::from_modules(modules, 1)
                .err()
                .unwrap()
                .to_string();
            assert!(error.contains(reason), "{error}");
        }
        let files = input(&format!(
            "fn pass<T>(x:own T) {{ if true {{ let view=x; inspect(view) }}; sink(move x) }}
             fn inspect<T>(x:T) {{ monitor(x); monitor(x) }}
             fn root(items:own {ty}) {{ if true {{ let view=items; inspect(view) }}; pass(move items) }}"
        ));
        build(&files).unwrap();
        Release::compile(&files).unwrap().instantiate().unwrap();
    }
    rejects(
        &input(
            "fn pass<T>(x:own T,cb:fn(inout T)->i32) { let view=x; cb(&x); monitor(view) }
         fn bump(x:inout [i32])->i32 { x[0]+=1; x[0] }
         fn root(xs:own [i32]) { pass(move xs,bump) }",
        ),
        "共享的集合来源",
    );
    let indexed = |index: &str| {
        input(&format!(
            "fn change<T>(x:inout T) {{}}
         fn pass<T>(x:inout [T], i:i32) {{ let view=x[0]; change(&x[{index}]); monitor(view) }}
         fn root(xs:inout [[i32]]) {{ pass(&xs,1) }}"
        ))
    };
    for index in ["0", "i"] {
        rejects(&indexed(index), "共享的集合来源");
    }
    build(&indexed("1")).unwrap();
    Release::compile(&indexed("1"))
        .unwrap()
        .instantiate()
        .unwrap();
    let files = input(
        "fn pass<T>(x:T) { sink(move x) }
         fn root() { pass(9) }",
    );
    let mut instance = Release::compile(&files).unwrap().instantiate().unwrap();
    instance.invoke("jobs::root", &[]).unwrap();
    assert_eq!(instance.take_host_requests()[0].args, [json!(9)]);
}

#[test]
fn generic_array_elements_must_be_independent_when_stored() {
    let files = faux::library::complete(
        input(
            "fn store<T>(x:T,ys:inout [T]){ ys.push(x) }
         fn root(xs:[i32],ys:inout [[i32]]){ store(xs,&ys) }",
        )
        .to_vec(),
    );
    rejects(&files, "独立的集合");
    let files = input(
        "fn copy<T>(xs:ref [T]) { var local=xs.clone(); sink(move local) }
         fn root() { var values=[10,20]; copy(&values); sink(move values) }",
    );
    let mut instance = Release::compile(&files).unwrap().instantiate().unwrap();
    instance.invoke("jobs::root", &[]).unwrap();
    let requests = instance.take_host_requests();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|r| r.args == [json!([10, 20])]));
}
