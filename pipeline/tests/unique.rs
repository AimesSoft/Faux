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
        path: "jobs.fx".into(),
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
