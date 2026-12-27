module checkout : any

fn shipping(items: i32) -> i32 {
    4 + items
}

fn total(subtotal: i32, items: i32) -> i32 {
    subtotal + shipping(items)
}

fn main() -> i32 {
    total(100, 2)
}
