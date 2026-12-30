module step : sim
use calculator.{Register, transform}

extend Register { step: i32 = 3 }

// 让递增键采用使用者配置的步长。
patch stride on transform {
    around(n, op) -> i32 {
        if op.offset == 1 { n + calculator.tape.step } else { next(n, op) }
    }
}
