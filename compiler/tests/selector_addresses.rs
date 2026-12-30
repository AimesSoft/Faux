use faux::{
    SourceFile,
    ast::{Block, DeclKind, ExprKind, StmtKind},
    code::Value,
    emit_artifacts, parse_sources,
    run::Session,
};

fn files(source: &[&str]) -> Vec<SourceFile> {
    source
        .iter()
        .enumerate()
        .map(|(n, text)| SourceFile {
            path: format!("{n}.fox"),
            text: text.to_string(),
            is_mod: n > 0,
        })
        .collect()
}

fn run(input: &[SourceFile]) -> Value {
    let mut session = Session::new(faux::build(input).unwrap().code, &[]).unwrap();
    session.call("quote::read", vec![]).unwrap()
}

fn read_body(source: &str) -> Block {
    let parsed = parse_sources(&files(&[source])).unwrap();
    let DeclKind::Routine(routine) = &parsed[0].1.decls.last().unwrap().kind else {
        panic!()
    };
    routine.body.clone().unwrap()
}

#[test]
fn a_clause_number_selects_the_same_entry_in_source_and_artifacts() {
    let host = "module quote : sim\nfn read()->i32 { 2 }";
    let layer = "module tax : sim\npatch pair on quote.read { map(x){x*3}, map(x){x+1} }";
    for (ordinal, name, value) in [(1, "pair", 14), (2, "pair@2", 24)] {
        let patch = format!(
            "module edits : sim\npatch change on tax.pair at clause {ordinal} {{ map(v){{v+5}} }}"
        );
        let source = files(&[host, layer, &patch]);
        let target = &emit_artifacts(&source).unwrap()[2].patches[0].target;
        assert_eq!(target.decl.name, name);
        assert_eq!(target.key, "$entry");
        assert_eq!(run(&source), Value::Int(value));
    }
    for selector in ["tax.pair at clause 3", "quote.read at clause 1"] {
        let patch = format!("module edits : sim\npatch change on {selector} {{ map(v){{v+5}} }}");
        assert!(emit_artifacts(&files(&[host, layer, &patch])).is_err());
    }
}

#[test]
fn node_and_whole_expression_keep_their_argument_evaluation_phase() {
    let host = "module quote : sim
var seen:i32=0
fn tick()->i32 { seen+=1; 4 }
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 { let v=inc(tick()); 100*seen+v }";
    let body = read_body(host);
    let StmtKind::Let {
        value: Some(expr), ..
    } = &body.stmts[0].kind
    else {
        panic!()
    };
    assert!(matches!(expr.kind, ExprKind::Call { .. }));
    let id = expr.id.0;
    for (prefix, params, suffix, value) in [("", "(n)", "", 109), ("expr ", "", "$expr", 9)] {
        let patch = format!(
            "module edits : sim\npatch change on quote.read at {prefix}node {id} {{ replace{params}{{9}} }}"
        );
        let source = files(&[host, &patch]);
        let target = &emit_artifacts(&source).unwrap()[1].patches[0].target;
        assert_eq!(target.key, format!("e{id}{suffix}"));
        assert_eq!(run(&source), Value::Int(value));
    }
    for (name, id) in [("inc", id), ("read", u32::MAX)] {
        let patch = format!(
            "module edits : sim\npatch change on quote.{name} at node {id} {{ map(v){{v+1}} }}"
        );
        assert!(emit_artifacts(&files(&[host, &patch])).is_err());
    }
}

#[test]
fn whole_nodes_can_also_select_a_statement_or_block() {
    let host = "module quote : sim\nfn read()->i32 { var n=3; n+=2; n }";
    let body = read_body(host);
    let stmt = body.stmts[1].id.0;
    let block = body.id.0;
    let patch = format!(
        "module edits : sim
patch omit on quote.read at expr node {stmt} {{ replace {{}} }}
patch triple on quote.read at expr node {block} {{ map(v){{3*v}} }}"
    );
    let source = files(&[host, &patch]);
    let graph = emit_artifacts(&source).unwrap();
    assert_eq!(graph[1].patches[0].target.key, format!("s{stmt}$stmt"));
    assert_eq!(graph[1].patches[1].target.key, format!("b{block}"));
    assert_eq!(run(&source), Value::Int(9));
}

#[test]
fn numbered_selectors_require_positive_numbers_and_explicit_phases() {
    for selector in [
        "clause 0",
        "expr clause 1",
        "node 0",
        "node -1",
        "node 4294967296",
        "expr node",
    ] {
        let patch = format!(
            "module edits : sim\npatch change on quote.read at {selector} {{ replace{{9}} }}"
        );
        assert!(parse_sources(&files(&[&patch])).is_err(), "{selector}");
    }
}

#[test]
fn generated_entry_targets_keep_the_declaring_module_and_full_symbol() {
    let alpha = "module alpha : sim\nregistry Stock:i32";
    let beta = "module beta : sim\nregistry Stock:i32";
    let host = "module quote : sim
define alpha.Stock.item=1
define beta.Stock.item=4
fn read()->i32 {
    var out=0
    for (_,item) in alpha.Stock { out+=item*10 }
    for (_,item) in beta.Stock { out+=item }
    out
}";
    let input = |name: &str| {
        let patch = format!(
            r#"module edits : sim
const quote:i32=0
patch increase on quote.#generated."{name}" {{ map(v){{v+2}} }}"#
        );
        files(&[alpha, beta, host, &patch])
    };
    for (symbol, expected) in [("$Stock.item", 34), ("$beta.Stock.item", 16)] {
        let source = input(symbol);
        let target = &emit_artifacts(&source).unwrap()[3].patches[0].target;
        assert_eq!(target.decl.pkg, "quote");
        assert_eq!(target.decl.name, symbol);
        assert_eq!(run(&source), Value::Int(expected));
    }
    for symbol in [
        "$alpha.Stock.item",
        "$Stock.missing",
        "Stock.item",
        "$Stock..item",
        "$.item",
    ] {
        assert!(emit_artifacts(&input(symbol)).is_err(), "{symbol}");
    }
}

#[test]
fn nonvalue_nodes_are_rejected_with_a_diagnostic() {
    let host = "module quote : sim
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 { inc(2) }";
    let body = read_body(host);
    let StmtKind::Expr(expr) = &body.stmts[0].kind else {
        panic!()
    };
    let ExprKind::Call { callee, .. } = &expr.kind else {
        panic!()
    };
    for prefix in ["", "expr "] {
        let patch = format!(
            "module edits : sim\npatch change on quote.read at {prefix}node {} {{ replace{{9}} }}",
            callee.id.0
        );
        let source = files(&[host, &patch]);
        assert!(faux::build(&source).is_err());
        assert!(emit_artifacts(&source).is_err());
    }
}

#[test]
fn position_bindings_record_the_checked_node_even_when_the_patch_is_dormant() {
    use faux::{ast::Pos, core::Id};
    let host = "module quote : sim
struct Row { cost:i32=3 }
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 {
    let a=inc(2)
    a
}";
    let edit = "module edits : sim
patch dormant when false on quote.read at @5:11 { map(n){n+9} }";
    let syntax = parse_sources(&files(&[host, edit])).unwrap();
    let source = &syntax[0].1;
    let positions = faux::selector_positions(source);
    let DeclKind::Record { fields, .. } = &source.decls[0].kind else {
        panic!()
    };
    let cost = fields[0].default.as_ref().unwrap();
    assert_eq!(positions[&cost.id], cost.pos);
    let body = read_body(host);
    assert_eq!(positions[&body.id], body.pos);
    let statement = &body.stmts[0];
    assert_eq!(positions[&statement.id], statement.pos);
    let StmtKind::Let {
        value: Some(call), ..
    } = &statement.kind
    else {
        panic!()
    };
    let ExprKind::Call { callee, .. } = &call.kind else {
        panic!()
    };
    assert_eq!(positions[&call.id], Pos { line: 5, col: 11 });
    assert_eq!(positions[&call.id], positions[&callee.id]);
    let (_, bindings) = faux::emit_release_bindings(syntax).unwrap();
    let patch = Id::named("edits".into(), "dormant".into());
    assert_eq!(bindings.position_sites[&patch], (0, call.id));
}
