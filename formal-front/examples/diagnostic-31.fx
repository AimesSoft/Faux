module addon : sim
use sample.*
extend Mode { Pause else Mode.Idle {
patch change on adjust at expr #amount { add 9 }
