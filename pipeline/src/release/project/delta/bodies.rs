//! 文件内可单独修订的部分与结构化编辑共用签名和比较规则。
//! 其余声明结构变化交给调用方处理，不在这里撤回或重建模块。
use super::*;
use crate::link::key;
use crate::release::revision::{comparable_body, without_bodies};
use ast::{Advice, Block, DeclKind, Expr, Routine};

pub(super) fn edits(
    base: &Release,
    index: usize,
    new: &File,
) -> Result<Option<Vec<Value>>, String> {
    let old = &base.syntax()[index].1;
    if !equivalent(&without_bodies(old), &without_bodies(new)) {
        return Ok(None);
    }

    // 签名相同才允许按声明顺序配对。登记的编辑地址由原版的展开结果决定，
    // 不能根据登记名猜测，也不能拿新版文件的节点号去查旧版。
    let pkg = &base.modules()[index].pkg;
    let mut registrations = BTreeMap::new();
    let mut applications = BTreeMap::new();
    for id in base.entry_values.keys().filter(|id| id.pkg == *pkg) {
        if let Some(at) = base.entry_index(old, id) {
            registrations.insert(at, key(id));
        } else if let Some(at) = base.form_index(id) {
            applications.insert(at, key(id));
        }
    }

    let mut delta = Delta {
        old,
        new,
        edits: vec![],
    };
    for (i, (left, right)) in old.decls.iter().zip(&new.decls).enumerate() {
        use DeclKind::*;
        match (&left.kind, &right.kind) {
            (Routine(a), Routine(b)) => delta.routine(pkg, a, b)?,
            (Generate { name, body: a, .. }, Generate { body: b, .. }) => {
                delta.block(json!({"revise":format!("{pkg}::{name}")}), a, b)?;
            }
            (Const { name, value: a, .. }, Const { value: b, .. }) => {
                delta.expr(json!({"revise":format!("{pkg}::{name}")}), a, b)?;
            }
            (State { name, value: a, .. }, State { value: b, .. }) => {
                delta.optional(&format!("{pkg}::{name}"), a.as_ref(), b.as_ref(), "default")?;
            }
            (Define(a), Define(b)) => {
                let Some(owner) = registrations.get(&i) else {
                    return Ok(None);
                };
                delta.expr(json!({"revise":owner}), &a.value, &b.value)?;
            }
            (Patch(a), Patch(b)) => {
                let name = format!("{pkg}::{}", a.name);
                if let (Some(x), Some(y)) = (&a.when, &b.when) {
                    delta.expr(json!({"revise":name,"condition":true}), x, y)?;
                }
                for (n, (x, y)) in a.advice.iter().zip(&b.advice).enumerate() {
                    let owner = if n == 0 {
                        name.clone()
                    } else {
                        format!("{name}@{}", n + 1)
                    };
                    let edit = json!({"revise":owner});
                    if let (Advice::Adjust { amount: x, .. }, Advice::Adjust { amount: y, .. }) =
                        (x, y)
                    {
                        delta.expr(edit, x, y)?;
                    } else if let (Some(x), Some(y)) = (x.body(), y.body()) {
                        delta.block(edit, x, y)?;
                    }
                }
            }
            _ => {}
        }
    }
    for (i, ((_, a), (_, b))) in old.applications.iter().zip(&new.applications).enumerate() {
        if a.routine.body.is_some() {
            delta.routine(pkg, &a.routine, &b.routine)?;
        }
        let Some(owner) = applications.get(&i) else {
            return Ok(None);
        };
        let left = a.clauses.iter().flat_map(|(_, values)| values);
        let right = b.clauses.iter().flat_map(|(_, values)| values);
        for (n, ((_, x), (_, y))) in left.zip(right).enumerate() {
            delta.expr(json!({"revise":owner,"formArgument":n}), x, y)?;
        }
    }
    // 成员地址属于被扩展的类型，但表达式属于贡献该字段或变体的模块。
    for (owner, field) in base.fields() {
        if field.package == index {
            delta.optional(
                &owner,
                field.expression(old),
                field.expression(new),
                "required",
            )?;
        }
    }
    Ok(Some(delta.edits))
}

struct Delta<'a> {
    old: &'a File,
    new: &'a File,
    edits: Vec<Value>,
}

impl Delta<'_> {
    fn routine(&mut self, pkg: &str, left: &Routine, right: &Routine) -> Result<(), String> {
        let owner = format!("{pkg}::{}", left.name.join("."));
        for (a, b) in left.params.iter().zip(&right.params) {
            if let (Some(x), Some(y)) = (&a.default, &b.default) {
                self.expr(json!({"revise":owner,"parameter":a.binder.name}), x, y)?;
            }
        }
        if let (Some(a), Some(b)) = (&left.body, &right.body) {
            self.block(json!({"revise":owner}), a, b)?;
        }
        Ok(())
    }

    fn optional(
        &mut self,
        owner: &str,
        left: Option<&Expr>,
        right: Option<&Expr>,
        missing: &str,
    ) -> Result<(), String> {
        match (left, right) {
            (Some(a), Some(b)) => self.expr(json!({"revise":owner}), a, b)?,
            (None, Some(expr)) => {
                let body = syntax::extract(self.new, &syntax::expression_block(self.new, expr)?);
                self.edits.push(json!({"revise":owner,"body":body}));
            }
            (Some(_), None) => self
                .edits
                .push(json!({"revise":owner,"body":{(missing):true}})),
            (None, None) => {}
        }
        Ok(())
    }

    fn expr(&mut self, edit: Value, a: &Expr, b: &Expr) -> Result<(), String> {
        self.block(
            edit,
            &syntax::expression_block(self.old, a)?,
            &syntax::expression_block(self.new, b)?,
        )
    }

    fn block(&mut self, mut edit: Value, a: &Block, b: &Block) -> Result<(), String> {
        if comparable_body(a, &self.old.state_args)? != comparable_body(b, &self.new.state_args)? {
            edit["body"] = json!(syntax::extract(self.new, b));
            self.edits.push(edit);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux::SourceFile;

    fn compile(files: &[&str]) -> Release {
        let sources = files
            .iter()
            .enumerate()
            .map(|(i, text)| SourceFile {
                path: format!("{i}.fx"),
                text: text.to_string(),
                is_mod: i > 0,
            })
            .collect::<Vec<_>>();
        Release::compile(&sources).unwrap()
    }

    fn compare(base: &Release, rebuilt: &Release, index: usize) -> Vec<Value> {
        let new = &rebuilt.syntax()[index].1;
        let edits = edits(base, index, new).unwrap().unwrap();
        let revised = base.edit(&json!(edits)).unwrap();
        let reopened = Release::decode(&revised.encode().unwrap()).unwrap();
        assert!(equivalent(&reopened.syntax()[index].1, new));
        edits
    }

    #[test]
    fn renumbering_does_not_hide_a_change_to_a_state_type_argument() {
        let source = "module counters : sim
            var count<T>:i32=0
            fn adjust_fee()->i32 { 3 }
            fn first()->i32 { count<i32> }
            fn second()->i32 { count<bool> }";
        let base = compile(&[source]);
        let moved = format!("\n\n{}", source.replace("{ 3 }", "{ 2 + 1 }"));
        let moved = compile(&[&moved]);
        let delta = compare(&base, &moved, 0);
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0]["revise"], "counters::adjust_fee");
        let swapped = compile(&[&source.replace("count<i32>", "count<bool>")]);
        let delta = compare(&base, &swapped, 0);
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0]["revise"], "counters::first");
        let renamed = compile(&[&source.replace("first", "previous")]);
        assert!(edits(&base, 0, &renamed.syntax()[0].1).unwrap().is_none());
    }

    #[test]
    fn the_first_expression_can_begin_with_a_typed_state_read() {
        let host = "module counters : sim
            var enabled<T>:bool=true
            fn total()->i32 { 3 }";
        let extra = "module discounts : sim
            patch pair when counters.enabled<i32> on counters.total { map(v){v+1} }";
        let next = extra.replace("<i32>", "<bool>");
        let delta = compare(&compile(&[host, extra]), &compile(&[host, &next]), 1);
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0]["condition"], true);
    }

    #[test]
    fn a_single_expression_block_survives_both_directions_of_a_revision() {
        let scalar = compile(&["module terms : sim\nfn step(n:i32=3)->i32 { n }"]);
        let block = compile(&["module terms : sim\nfn step(n:i32={3})->i32 { n }"]);
        assert_eq!(compare(&scalar, &block, 0).len(), 1);
        assert_eq!(compare(&block, &scalar, 0).len(), 1);
    }

    #[test]
    fn forms_defaults_and_explicit_entries_keep_their_own_edit_addresses() {
        let source = "module bookings : sim
            struct Slot { n:i32 }
            registry Slots:Slot
            form slot for Slots { count:n }
            struct Action { apply:sim fn(i32)->i32 }
            registry Actions:Action
            form actionrow for Actions { body:apply }
            slot record count 7
            actionrow record(n:i32=2)->i32 { n + 1 }
            define Slots.extra = Slot { n:5 }";
        let next = source
            .replace("count 7", "count 8")
            .replace("=2", "=4")
            .replace("n + 1", "n - 1")
            .replace("n:5", "n:6");
        let delta = compare(&compile(&[source]), &compile(&[&next]), 0);
        assert_eq!(delta.len(), 4);
        assert!(delta.iter().any(|e| e["formArgument"] == 0));
        assert!(
            delta
                .iter()
                .any(|e| e["revise"] == "bookings::record" && e["parameter"] == "n")
        );
    }

    #[test]
    fn reverting_initializers_and_generated_data_does_not_reintroduce_the_module() {
        let original = r#"module stock : sim
            stage seed
            struct Item { n:i32=2 }
            registry Stock:Item
            generate supply in seed { define Stock["supplied"] = Item { n:6 } }
            var offset:i32=4
            const rate:i32=9"#;
        let changed = original
            .replace("n:i32=2", "n:i32")
            .replace("n:6", "n:8")
            .replace("offset:i32=4", "offset:i32=default")
            .replace("rate:i32=9", "rate:i32=10");
        let old = compile(&[original]);
        let new = compile(&[&changed]);
        let delta = compare(&old, &new, 0);
        assert_eq!(delta.len(), 4);
        assert!(delta.iter().any(|e| e["body"]["required"] == true));
        assert!(delta.iter().any(|e| e["body"]["default"] == true));
        assert_eq!(compare(&new, &old, 0).len(), 4);
    }

    #[test]
    fn a_contributing_module_can_change_an_extension_and_two_clauses_together() {
        let host = "module book : sim
            struct Item { key:i32 }
            enum Grade { Base, Plus(i32) }
            fn total()->i32 { 3 }";
        let extra = "module promo : sim
            use book.*
            extend Item { margin:i32 = 7 }
            extend Grade { Beta(x:i32) else Grade.Plus(x+3) }
            patch pair when false on total { map(v){v*2}, map(v){v+1} }";
        let next = extra
            .replace("= 7", "= 8")
            .replace("x+3", "x+4")
            .replace("false", "true")
            .replace("v*2", "v*3")
            .replace("v+1", "v+2");
        let delta = compare(&compile(&[host, extra]), &compile(&[host, &next]), 1);
        assert_eq!(delta.len(), 5);
        assert!(delta.iter().any(|e| e["condition"] == true));
        assert!(delta.iter().any(|e| e["revise"] == "promo::pair@2"));
        assert!(delta.iter().any(|e| e["revise"] == "book::Item.margin"));
        assert!(delta.iter().any(|e| e["revise"] == "book::Grade.Beta"));
    }
}
