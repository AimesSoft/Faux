module notebook : sim
use std.program.*

var ticket: i64 = 0
var last_report: Text = ""
var observed: Text = ""

fn score(n: i32) -> i32 { n + 1 }
fn version() -> Text { current_program() }
fn describe(id: Text) -> Text { inspect_definition(id) }
fn report() -> Text { last_report }
fn outcome() -> Text { adoption_result(ticket) }
fn release_ticket() { forget_result(ticket) }

fn apply(change: Text) -> i32 {
    last_report = analyze_change(change)
    ticket = request_adoption(change)
    observed = adoption_result(ticket)
    score(1)
}

fn revise(amount: i32) -> i32 {
    apply(patch_integer("extra::bonus", "notebook::score", "$entry", "add", amount))
}

fn compose(edits: Text) -> i32 { apply(build_change(edits)) }
fn fail(amount: i32) -> i32 { revise(amount); 1 / (amount - amount) }

// 在当前工作的版本中查询一次使用，从结果里取得拥有它的定义和语义位置。
fn adjust_use(id: Text, callee: Text, pointer: Text, amount: i32) -> i32 {
    let site = read_property(inspect_definition(callee), pointer)
    let owner = read_property(site, "/owner")
    let key = read_property(site, "/key")
    apply(patch_integer(id, owner, key, "add", amount))
}

fn status() -> Text { read_property(outcome(), "/status") }

var after_resume: i32 = 0
task change_after_wait(amount: i32) {
    let before = revise(amount)
    yield
    after_resume = score(1) + before
}

fn alternate(n: i32) -> i32 { n + 10 }

fn transplant(source: Text, target: Text) -> i32 {
    let definition = inspect_definition(source)
    let body = read_property(definition, "/editableBody")
    apply(revise_definition(target, body))
}

// 接收独立作者各自绑定到同一版的变更。合并失败时不会申请采用。
fn apply_batch(changes: [Text]) -> i32 {
    let combined = compose_changes(changes)
    if read_property(combined, "/base") != current_program() {
        last_report = combined
        return score(1)
    }
    apply(combined)
}

fn review(edits:Text, name:Text) -> Text { preview_edits(edits, name) }

fn caption() -> Text { "before" }

// pointer 从该版本定义的 editableBody 起算。文字内容由程序按 JSON 字符串编码。
fn edit_text(version: Text, id: Text, pointer: Text, content: Text) -> Text {
    if version != current_program() { return "Stale" }
    let body = read_property(inspect_definition(id), "/editableBody")
    let revised = replace_property(body, pointer, quote_text(content))
    let change = revise_definition(id, revised)
    if read_property(change, "/base") != version { return change }
    last_report = analyze_change(change)
    ticket = request_adoption(change)
    status()
}
