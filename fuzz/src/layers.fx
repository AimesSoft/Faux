module layers : sim
use sample.*
extend Item { bonus:i32 = 3 }
extend Mood { Busy else Mood.Awake }
patch active on mood { replace() { Mood.Busy } }
patch busy when true on weight at match Mood { case Mood.Busy { 3 } }
patch inside on adjust at init raw { map(result) { result + host.value } }
patch called on adjust at call score { after { world.counter.n += 1 } }
patch wrapped on score { around(value) { if value == 2 { return 7 }; next(value) + next(value) } }
patch pause on later { before { yield } }
