module addon : sim
use sample.*
extend Mode { Pause else Mode.Idle sim
patch change on adjust at expr #amount { add 3 }
