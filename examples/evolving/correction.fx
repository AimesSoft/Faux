module correction : sim

patch premium on rule.double at call weight {
    around(value) { next(value) + 3 }
}
