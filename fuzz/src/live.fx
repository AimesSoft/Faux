module sample : sim
phase tick
stage content
stage finalized after content
struct Entry { n:i32 }
registry Entries: Entry
define Entries.base = Entry { n:2 }
generate extra in content { define Entries["extra"] = Entry { n:3 } }
generate summarize in finalized { var total = 0; for (_,entry) in Entries { total += entry.n }; define Entries["sum"] = Entry { n:total } }
component Item { n:i32 }
component Tag { n:i32 }
event Pulse { n:i32 }
resource counter { age:i32, n:i32, seq:[i32], cache:Map<i32,i32> }
enum Mood { Awake }
fn mood() -> Mood { Mood.Awake }
fn weight(m:Mood) -> i32 { match m { Mood.Awake => 1 } }
fn score(value:i32) -> i32 { value + weight(mood()) }
fn adjust(value:i32) -> i32 { let raw = score(value); #amount (raw + OFFSET) }
task later() { yield; yield; world.counter.n += 1 }
action timed() { world.counter.n += 2 }
system advance in tick {
 if world.counter.age == 0 { BATCH }
 world.counter.age += 1
 alias sequence = world.counter.seq
 alias table = world.counter.cache
 world.counter.seq = [world.counter.age, 2]
 world.counter.cache = Map()
 table[0] = sequence[1]
 alias slot = world.counter.seq[0]
 alias cached = world.counter.cache[0]
 for (id,item) in query(&Item) {
   item.n += 1
   slot += 1
   cached += 1
   emit Pulse { n: adjust(item.n) }
   id.add(Tag { n:item.n })
   id.remove(Tag)
   if item.n >= LIMIT { destroy(id); let fresh = spawn(Item { n:0 }) }
 }
 world.counter.n += slot + cached
 start later()
 schedule(timed(), frames:2)
}
system receive in tick after advance { for pulse in events(Pulse) { world.counter.n += pulse.n } }
