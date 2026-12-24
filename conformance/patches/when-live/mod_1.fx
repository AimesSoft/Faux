module m : sim
use t.*
patch a when out.calls >= 2 on f { around(x) { next(x + 1) + next(x) } }
patch b when out.calls >= 3 on g { replace(x) { 50 } }
patch c when out.calls < 3 on h { map(r) { r * 2 } }
patch d when out.calls == 1 on h {
    before { out.log += 1 }
    after { out.log += 10 }
}
