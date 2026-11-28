module addon : sim
use sample.*
extend Mode { Pause else { . Idle }
patch change on adjust at expr #amount { add 10 }
