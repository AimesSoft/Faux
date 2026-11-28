module sample : sim
phase tick
struct Signal { value : i32 }
resource counter { value : i32 }
fn adjust ( arg : i32 ) -> i32 { ( arg ) }
system advance in tick { for signal in inputs ( ) { world . counter . value }
( ( ( ( ) ) ) ) }
