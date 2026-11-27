module m : sim
use t.*
patch a when false on f { replace() { 9 } }
