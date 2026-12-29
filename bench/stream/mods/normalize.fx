module normalize : sim
use stream.transform.*
use stream.model.*

extend Mode { Idle else Mode.Paused }
patch paused on active at match Mode { case Mode.Idle { true } }
patch limit on update { around(value, scale, delta) {
    next(value, scale, delta) % 64
} }
