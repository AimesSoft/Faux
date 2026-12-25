module m : sim
use std.game.*
patch a on std.game.destroy { before { print("gone") } }
