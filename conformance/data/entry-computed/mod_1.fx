module m : sim
use t.*
patch dearer on price { around(rank, bonus) { next(rank + 1, bonus) + 1 } }
patch lighter on Items.large { map(item) { item with { weight: item.weight - 0.25 } } }
