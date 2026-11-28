module addon : sim
use sample.*
resource clock { ready: bool }
fn ready() -> bool { world.clock.ready }
extend Mode { Pause else if ready() { Mode.Idle } else { Mode.Idle } }
