module panel : sim

struct Component { id: i32, title: Text }
struct State {
    children: [Component] = []
    selected: i32 = 0
    input: Text = ""
    dragging: i32 = 0
    generation: i64 = 0
}
var panel: State = default

fn add(id: i32, title: Text) {
    panel.children.push(Component { id: id, title: title })
}

fn layout() {
    add(10, "Input")
    add(20, "Move")
}

fn contains(id: i32) -> bool {
    for child in panel.children {
        if child.id == id { return true }
    }
    false
}

fn rebuild(generation: i64) {
    panel.children.clear()
    layout()
    if not contains(panel.selected) {
        panel.selected = 0
        panel.input = ""
    }
    if not contains(panel.dragging) { panel.dragging = 0 }
    panel.generation = generation
}

fn edit(text: Text) { panel.input = text }
fn drag(id: i32) { if contains(id) { panel.dragging = id } }

fn click(generation: i64, id: i32) -> bool {
    if generation != panel.generation or not contains(id) { return false }
    panel.selected = id
    true
}
