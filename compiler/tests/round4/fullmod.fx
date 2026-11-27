module m : sim
use t.*
patch a on g at expr #site { before { let x = mark(1) } }
patch b on g at call f { before { let x = mark(3) } }
patch c on f { after { let x = mark(5) } }
