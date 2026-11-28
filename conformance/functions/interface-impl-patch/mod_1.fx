module m : sim
patch reverse on t.IntOrder.less {
    linear around(left, right) { next(right, left) }
}
patch reverse_call on t.less at call Ordered.less {
    linear around(left, right) { next(right, left) }
}
