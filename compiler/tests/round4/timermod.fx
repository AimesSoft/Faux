module m : sim
use t.*
system s in p { schedule(work(), frames: 1) }
