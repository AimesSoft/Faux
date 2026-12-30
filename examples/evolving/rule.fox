module rule : sim

fn weight(value: i32) -> i32 { value * 2 }

patch double on service.decode {
    around(message) {
        if message == "two" { weight(1) } else { next(message) }
    }
}
