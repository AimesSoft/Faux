module addon : sim
use sample.*
extend Mode { Pause else change.Idle }
patch change on adjust at expr #amount { add 10 }
