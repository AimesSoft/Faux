// 逐条解释简短命令。记忆键和当前值一起保存。
module calculator : sim

struct Register { value: i32, memory: i32, count: i32 }
var tape: Register = Register { value: 0, memory: 0, count: 0 }

struct Operation { factor: i32, offset: i32 }
registry Keys: Operation
form key for Keys { times: factor, plus: offset }
key double times 2 plus 0
key increment times 1 plus 1

fn transform(n: i32, op: Operation) -> i32 {
    n * op.factor + op.offset
}

fn press(command: Text) {
    match command {
        "M" => { tape.memory = tape.value }
        "R" => { tape.value += tape.memory }
        "++" => { tape.value = transform(tape.value, Keys[Keys.increment]) }
        "x2" => { tape.value = transform(tape.value, Keys[Keys.double]) }
        _ => { return }
    }
    tape.count += 1
}

fn run() {
    press("++")
    press("M")
    press("x2")
    press("R")
    press("ignore")
}
