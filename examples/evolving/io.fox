module client : sim
use std.io.*

fn save(path: Text, bytes: [i32]) -> Submission { write_file(path, bytes) }
fn load(path: Text) -> Submission { read_file(path) }
fn send(peer: Text) -> Submission { tcp_exchange(peer, [80,73,78,71], 2000) }
fn time() -> Submission { unix_millis() }
fn result(id: i64) -> Completion { poll_io(id) }
fn cancel(id: i64) -> Completion { cancel_io(id) }
fn pending() -> [i64] { pending_io() }
