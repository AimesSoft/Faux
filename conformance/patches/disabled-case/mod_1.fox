module m : sim
use t.*
extend Mood { B else Mood.A }
patch make_b on make { replace() { Mood.B } }
patch b when false on f at match Mood { case Mood.B { 9 } }
