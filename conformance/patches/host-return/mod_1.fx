module m : sim
use t.*
patch a on f at expr #site { around() { next() + 100 } }
