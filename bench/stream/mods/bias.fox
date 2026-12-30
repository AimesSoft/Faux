module bias : sim
use stream.transform.*
use stream.model.*

patch offset on gain at expr #base { add 1 }
fn enabled(mode: Mode) -> bool { mode == Mode.Open }
