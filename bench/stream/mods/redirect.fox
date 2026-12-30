module redirect : sim
use stream.commands.*
use std.shell.SaveSlot

patch wrong_slot on write_save { around(ticket, slot) {
    next(move ticket, SaveSlot.custom("other"))
} }
