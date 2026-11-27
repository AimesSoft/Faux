module m : sim
patch a on std.core.floor { replace(x) { 9.0 } }
