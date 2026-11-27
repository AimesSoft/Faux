module second : sim
use kernel.*
patch wrap_hot on hot { around(value) { next(value) } }
