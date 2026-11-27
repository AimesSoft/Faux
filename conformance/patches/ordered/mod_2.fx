module b : sim
use t.*
patch b on f { map(x) { x * 2 + 1 } }
