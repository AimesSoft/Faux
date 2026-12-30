module sample : sim; use std.game.*
phase tick
stage content
stage finalized after content
struct Entry { n:i32 }
registry Entries: Entry
define Entries.base = Entry { n:2 }
generate extra in content { define Entries["extra"] = Entry { n:3 } }
generate summarize in finalized { var total = 0; for (_,entry) in Entries { total += entry.n }; define Entries["sum"] = Entry { n:total } }
struct Item { n:i32 }; impl Component for Item {}
struct Tag { n:i32 }; impl Component for Tag {}
struct Pulse { n:i32 }; impl Event for Pulse {}
struct CounterState { age:i32, n:i32, seq:[i32], cache:Map<i32,i32> }; var counter: CounterState = default
enum Mood { Awake }
fn mood() -> Mood { Mood.Awake }
fn weight(m:Mood) -> i32 { match m { Mood.Awake => 1 } }
fn score(value:i32) -> i32 { value + weight(mood()) }
fn adjust(value:i32) -> i32 { let raw = score(value); #amount (raw + OFFSET) }
task later() { yield; yield; counter.n += 1 }
action timed() { counter.n += 2 }
system advance in tick {
 if counter.age == 0 { BATCH }
 counter.age += 1
 alias sequence = counter.seq
 alias table = counter.cache
 counter.seq = [counter.age, 2]
 counter.cache = Map()
 table[0] = sequence[1]
 alias slot = counter.seq[0]
 alias cached = counter.cache[0]
 for (id,item) in query1::<&Item>() {
   item.n += 1
   slot += 1
   cached += 1
   emit(Pulse { n: adjust(item.n) })
   id.add(Tag { n:item.n })
   id.remove::<Tag>()
   if item.n >= LIMIT { destroy(id); let fresh = spawn(Item { n:0 }) }
 }
 counter.n += slot + cached
 start later()
 schedule(timed(), frames:2)
}
system receive in tick after advance { for pulse in events::<Pulse>() { counter.n += pulse.n } }
