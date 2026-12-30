use faux::{SourceFile, code::Value, emit_artifacts, run::Session};

fn sources(body: &str) -> [SourceFile; 2] {
    let original = "module lib.cart : sim
struct Row { n:i32=1 }
private fn Row.n(self:Row)->i32 { #increase self.n+10 }
fn sample()->i32 { let row=Row{}; 100*row.n+row.n() }";
    [
        SourceFile {
            path: "cart.fox".into(),
            text: original.into(),
            is_mod: false,
        },
        SourceFile {
            path: "change.fox".into(),
            text: format!("module change : sim\n{body}"),
            is_mod: true,
        },
    ]
}

#[test]
fn explicit_member_and_method_targets_are_independent_of_local_names() {
    let files = sources(
        "
        const lib:i32=0
        patch first on lib.cart.Row.#member.n { map(n){ n+2 } }
        patch second on lib.cart.#method.Row.n at #increase { map(n){ n+3 } }",
    );
    let artifact = emit_artifacts(&files).unwrap();
    let patches = &artifact[1].patches;
    assert_eq!(patches[0].target.decl.name, "$default.Row.n");
    assert_eq!(patches[1].target.decl.name, "Row.n");
    assert_eq!(patches[1].target.key, "increase");
    let mut session = Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        session.call("lib.cart::sample", vec![]).unwrap(),
        Value::Int(316)
    );
}

#[test]
fn edit_addresses_preserve_ordinary_privacy_and_must_match_the_target_kind() {
    for body in [
        "patch first on lib.cart.#method.Row.n { around(row) { row.n() } }",
        "patch first on lib.cart.#method.sample { add 1 }",
        "patch first on lib.cart.#method.Row.other { add 1 }",
        "patch first on lib.cart.Row.#member.missing { add 1 }",
        "patch first on lib.cart.Row.#undefined.n { add 1 }",
        "patch first on Row.#member.n { add 1 }",
        "use lib.cart.Row.#member.n",
        "fn run(row:lib.cart.Row)->i32 { row.#member.n }",
    ] {
        assert!(emit_artifacts(&sources(body)).is_err(), "{body}");
    }
}

#[test]
fn extended_fallback_and_its_namesake_method_can_both_be_layered() {
    let source = |path: &str, text: &str, is_mod| SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    };
    let files = [
        source(
            "enums.fox",
            "module forms.ship : sim
enum Kind { Basic(i32) }
fn Kind.Alt(self:Kind)->i32 { 2 }
fn get()->Kind { Kind.Basic(4) }
fn view(k:Kind)->i32 { match k {Kind.Basic(v)=>v} }
fn sample()->i32 { let k=get(); view(k)*100+k.Alt() }",
            false,
        ),
        source(
            "feature.fox",
            "module feature : sim
use forms.ship.*
extend Kind { Alt(n:i32) else Kind.Basic(#bump (n+1)) }
patch choose on get { replace(){ Kind.Alt(4) } }",
            true,
        ),
        source(
            "edits.fox",
            "module edits : sim
patch increase on forms.ship.Kind.#member.Alt at #bump {map(v){v+2}}
patch triple on forms.ship.#method.Kind.Alt {map(n){n*3}}",
            true,
        ),
    ];
    for (index, expected) in [402, 502, 706].into_iter().enumerate() {
        let mut app = Session::new(faux::build(&files[..=index]).unwrap().code, &[]).unwrap();
        assert_eq!(
            app.call("forms.ship::sample", vec![]).unwrap(),
            Value::Int(expected)
        );
    }
}
