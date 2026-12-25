module wind : sim; use std.game.*; use t.*
extend Element { arc(i32) else Element.fire }
extend Spot { layer: i32 = 5 }
patch more on fill { after { out.power[Element.arc(4)] = 7; out.power[Element.arc(-4)] = 8; out.spots[Spot { x: 1, layer: 0 }] = 3; out.seen.insert(Element.arc(1)) } }
