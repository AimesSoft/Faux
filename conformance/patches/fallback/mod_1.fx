module m : sim
use t.*
extend Mood { B else Mood.A }
patch make_b on make { replace() { Mood.B } }
