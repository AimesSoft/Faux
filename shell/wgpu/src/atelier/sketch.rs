//! Partial programs never enter the world. One short-lived worker at a time may
//! compile a complete prefix on a private board. Its only output to the game
//! is a picture, a few coordinates and the number of written cells.
use super::*;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;
use studio::{Context, Status};

#[derive(Default, PartialEq, Debug, Clone)]
pub(super) struct Trace {
    pub marks: Vec<i32>,
    pub count: i32,
}

// Select the highest changed cell per column. Position, material and removal
// are packed in an integer. The extreme columns and both ends are retained.
pub(super) fn trace(effects: &[Effect]) -> Trace {
    let mut cells = BTreeMap::<usize, i32>::new();
    let mut count = 0;
    for e in effects {
        if e.k != "cell" || !(0..BANK * 2).contains(&e.v) {
            continue;
        }
        count += 1;
        let (pos, _) = unpack_cell(e.v);
        cells
            .entry(pos / 32)
            .and_modify(|top| {
                if unpack_cell(*top).0 <= pos {
                    *top = e.v
                }
            })
            .or_insert(e.v);
    }
    let mut marks: Vec<_> = cells.values().copied().collect();
    if marks.len() > 42 {
        marks = (0..42).map(|i| marks[i * (marks.len() - 1) / 41]).collect();
    }
    Trace { marks, count }
}

// Cut only after a completed line. serde_json handles escapes in localized
// names, quoted braces, Unicode escapes and split UTF-8 stream fragments.
fn extract(s: &str) -> Option<(String, Option<i32>)> {
    let head = s
        .trim_start()
        .trim_start_matches("\x60\x60\x60json")
        .trim_start_matches("\x60\x60\x60")
        .trim_start();
    let off = head.find("\"code\"")?;
    let rest = head[off + 6..].trim_start().strip_prefix(':')?.trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let prefix = &head[..head.len() - rest.len()];
    let v: serde_json::Value = serde_json::from_str(&format!("{prefix}\"\"}}")).ok()?;
    if !matches!(v["tool"].as_str()?, "make" | "try") {
        return None;
    }
    let slot = v["replace"]
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| (0..128).contains(n));
    let mut raw = String::with_capacity(rest.len() + 1);
    raw.push_str(rest);
    raw.push('"');
    let mut de = serde_json::Deserializer::from_str(&raw);
    let code = String::deserialize(&mut de).ok()?;
    if code.len() > MAX_SOURCE || !code.contains("fn build") {
        return None;
    }
    let mut depth = 0;
    let mut line_end = None;
    let (mut quoted, mut escaped, mut comment) = (false, false, false);
    let bytes = code.as_bytes();
    for (i, &c) in bytes.iter().enumerate() {
        if comment {
            if c != b'\n' {
                continue;
            }
            comment = false;
        } else if escaped {
            escaped = false;
            continue;
        } else if quoted && c == b'\\' {
            escaped = true;
            continue;
        } else if c == b'"' {
            quoted = !quoted;
            continue;
        }
        if quoted {
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            comment = true;
            continue;
        }
        if c == b'{' {
            depth += 1;
            if depth > 48 {
                return None;
            }
        }
        if c == b'}' {
            if depth == 0 {
                return None;
            }
            depth -= 1;
            if depth == 0 && code[..=i].contains("fn build") {
                line_end = Some((i + 1, 0));
                break;
            }
        }
        if c == b'\n' {
            line_end = Some((i, depth));
        }
    }
    let (k, missing) = line_end?;
    let body = code[..k].trim_end();
    if !body.contains("fn build")
        || ![
            "stamp(", "row(", "disc(", "line(", "rect(", "pixel(", "dyed(", "fit(", "costume(",
            "put(", "fill(", "orb(", "erase(", "mound(", "tile(", "plant(", "place(", "actor(",
            "furnish(", "spring(", "magma(", "enlarge(", "crop(", "shape(", "oval(", "outline(", "art_line(",
        ]
        .iter()
        .any(|s| body.contains(s))
    {
        return None;
    }
    let mut source = body.to_owned();
    source.push('\n');
    source.push_str(&"}".repeat(missing));
    Some((source, slot))
}

#[derive(Default)]
pub(super) struct Live {
    prior: String,
    next: Option<Instant>,
    attempts: u8,
    closed: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Live {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release)
    }
}
impl Live {
    pub fn feed(&mut self, ctx: &Context, raw: &str) {
        if self.attempts >= 18
            || self.next.is_some_and(|n| Instant::now() < n)
            || self.worker.as_ref().is_some_and(|w| !w.is_finished())
            || ctx.cancelled()
        {
            return;
        }
        let Some((source, replace)) = extract(raw) else {
            return;
        };
        if source == self.prior {
            return;
        }
        self.prior = source.clone();
        self.attempts += 1;
        self.next = Some(Instant::now() + Duration::from_millis(420));
        let slot = replace
            .filter(|&n| ctx.project.pieces.iter().any(|q| q.id as i32 == n))
            .unwrap_or(ctx.slot);
        if !(0..128).contains(&slot) {
            return;
        }
        let mut world = ctx.project.board.clone();
        world.maker = slot + 1;
        world.bindings = ctx.project.bindings(slot);
        world.players.clear();
        if let Some(piece) = ctx.project.pieces.iter().find(|p| p.id == slot as usize)
            && (ctx.project.target == slot || ctx.project.mark < 0)
            && (0..2304).contains(&piece.focus)
        {
            piece.anchor(&mut world);
            if revision::has_revise(&source) {
                return;
            }
            if let Ok(ledger) = revision::Ledger::decode(&piece.ledger) {
                ledger.prepare(&mut world);
            }
        }
        let expired = self.closed.clone();
        let stop = ctx.stop.clone();
        let send = ctx.send.clone();
        self.worker = Some(std::thread::spawn(move || {
            let valid = || !expired.load(Ordering::Acquire) && !stop.load(Ordering::Relaxed);
            if !valid() {
                return;
            }
            let Ok(w) = run(Job {
                code: source,
                world,
                sketch: true,
                ..Job::default()
            }) else {
                return;
            };
            if !valid() {
                return;
            }
            let map = trace(&w.effects);
            if !map.marks.is_empty() {
                let _ = send.send(Status::Outline(map));
            }
            for pic in w.effects.iter().rev().filter(|e| e.k == "paint") {
                if !valid() {
                    return;
                }
                if let Ok(im) = crate::thumbnail::decode(&pic.s) {
                    let image = im.to_rgba8();
                    if !image.pixels().any(|p| p[3] > 63) {
                        continue;
                    }
                    let size = (image.width() * 128 + image.height()) as i32;
                    let _ = send.send(Status::Sketch(pic.s.clone(), size));
                    break;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefix_with_comments_braces_and_a_split_string() {
        let code = "fn build(){\n    step(\"书 \\\"} {\\\"\") // } \n    for i in 0..3 {\n        put(i,1,2,6)\n        step(\"还在";
        let mut json = serde_json::to_string(code).unwrap();
        json.pop();
        let (source, slot) = extract(&format!(
            "{{\"tool\":\"make\",\"replace\":4,\"code\":{json}"
        ))
        .unwrap();
        assert_eq!(slot, Some(4));
        let w = evaluate(Job {
            code: source,
            sketch: true,
            ..Job::default()
        })
        .unwrap();
        let map = trace(&w.effects);
        assert_eq!(map.count, 3);
        assert_eq!(map.marks.len(), 3);
        assert!(map.marks.iter().all(|v| v % 2048 == 9 * 64 + 6));
    }
    #[test]
    fn prefix_stops_at_build_and_does_not_publish_text_or_run_callbacks() {
        let complete = "fn build(){canvas(256,9,9)\n disc(4,4,3,512)}\nfn update(){erase(2,2,2)}";
        let raw = format!(
            "{{\"tool\":\"try\",\"code\":{}}}",
            serde_json::to_string(complete).unwrap()
        );
        let (source, _) = extract(&raw).unwrap();
        assert!(!source.contains("update"));
        let w = evaluate(Job {
            code: source,
            sketch: true,
            ..Job::default()
        })
        .unwrap();
        assert!(w.effects.iter().any(|op| op.k == "paint"));
        assert!(extract(&raw.replace("try", "talk")).is_none());
    }
    #[test]
    fn outline_is_bounded_and_keeps_top_of_tower() {
        let map = trace(
            &(0..SIZE as i32)
                .map(|i| Effect::num("cell", i * 64 + 7))
                .collect::<Vec<_>>(),
        );
        assert_eq!(map.count, SIZE as i32);
        assert_eq!(map.marks.len(), 42);
        assert_eq!(map.marks[0], 31 * 64 + 7);
        assert_eq!(*map.marks.last().unwrap(), SIZE as i32 * 64 - 57);
    }
}
