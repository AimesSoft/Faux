use super::{Layout, Op, Program, Region, Ty, layout_id, scalar, slot_uses};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn width(layouts: &BTreeMap<String, Layout>, ty: &str) -> Option<usize> {
    fn walk<'a>(layouts: &'a BTreeMap<String, Layout>, ty: &'a str, path: &mut BTreeSet<&'a str>) -> Option<usize> {
        if !path.insert(ty) {
            return None;
        }
        let result = match &layouts[ty] {
            Layout::Record(fields) => fields.values().try_fold(0, |size, field| {
                usize::checked_add(size, walk(layouts, field, path)?)
            }),
            Layout::Sum(cases) => cases.values().try_fold(1, |size, case| {
                Some(size.max(1usize.checked_add(walk(layouts, case, path)?)?))
            }),
            Layout::FixedArray(item, len) => walk(layouts, item, path).and_then(|size| size.checked_mul(*len)),
            layout if scalar(layout) => Some(1),
            _ => None,
        };
        path.remove(ty);
        result
    }
    walk(layouts, ty, &mut BTreeSet::new())
}

fn entity_option(layouts: &BTreeMap<String, Layout>, ty: &str) -> bool {
    matches!(&layouts[ty], Layout::Sum(cases) if cases.len() == 2
        && cases.get("none").is_some_and(|ty| matches!(&layouts[ty], Layout::Record(fields) if fields.is_empty()))
        && cases.get("some").is_some_and(|ty| layouts[ty] == Layout::Entity))
}

#[derive(Default)]
pub(super) struct Plan<'a> {
    pub roots: BTreeMap<&'a str, usize>,
    pub places: BTreeSet<&'a str>,
    pub values: BTreeMap<&'a str, usize>,
    pub comparisons: BTreeSet<usize>,
}

impl<'a> Plan<'a> {
    pub fn build(program: &Program, region: &'a Region, predecessors: &[Vec<usize>], kept: &BTreeSet<String>) -> Self {
        let layouts = &program.config.layouts;
        let uses = slot_uses(region);
        let mut defs = BTreeMap::new();
        let mut repeated = BTreeSet::new();
        let mut references = BTreeMap::<&str, Vec<usize>>::new();
        let mut children = BTreeMap::<&str, Vec<&str>>::new();
        let mut producers = BTreeMap::new();
        let mut aggregate_reads = BTreeMap::new();
        let mut equalities = BTreeMap::<&str, Vec<(usize, &str)>>::new();
        let mut roots = vec![];
        for (pc, step) in region.steps.iter().enumerate() {
            let (dst, src) = match &step.op {
                Op::Local(dst, src) | Op::ReadOnlyLocal(dst, src) => {
                    roots.push((dst.as_str(), src.as_str(), pc));
                    (dst, None)
                }
                Op::Field(dst, src, _) | Op::Case(dst, src, _) => (dst, Some(src)),
                Op::Index(dst, src, index)
                    if matches!(region.header.slots.get(index), Some(Ty::Value(ty)) if layouts[ty] == Layout::I32)
                        && matches!(region.header.slots.get(src), Some(Ty::Inout(ty) | Ty::ReadOnly(ty)) if matches!(layouts[ty], Layout::FixedArray(..))) => (dst, Some(src)),
                Op::Read(dst, src) | Op::Write(src, dst)
                    if matches!(region.header.slots.get(dst), Some(Ty::Value(ty)) if scalar(&layouts[ty])) => {
                    references.entry(src).or_default().push(pc);
                    continue;
                }
                Op::Read(_, src) if kept.contains(src) => continue,
                Op::Read(dst, src) => {
                    producers.insert(dst.as_str(), pc);
                    aggregate_reads.insert(dst.as_str(), src.as_str());
                    if entity_option(layouts, layout_id(super::slot_type(region, dst))) {
                        references.entry(src).or_default().push(pc);
                    }
                    continue;
                }
                Op::AdvanceEntity(dst, _) if entity_option(layouts, layout_id(super::slot_type(region, dst))) => {
                    producers.insert(dst.as_str(), pc);
                    continue;
                }
                Op::Equal(_, left, right, _) => {
                    equalities.entry(left).or_default().push((pc, right));
                    equalities.entry(right).or_default().push((pc, left));
                    continue;
                }
                Op::PackRecord(dst, fields) if fields.values().all(|src|
                    matches!(super::slot_type(region, src), Ty::Value(ty) if scalar(&layouts[ty]))) => {
                    producers.insert(dst.as_str(), pc);
                    continue;
                }
                Op::PackSum(dst, _, src) if scalar(&layouts[layout_id(super::slot_type(region, src))]) => {
                    producers.insert(dst.as_str(), pc);
                    continue;
                }
                _ => continue,
            };
            if defs.insert(dst.as_str(), pc).is_some() {
                repeated.insert(dst.as_str());
            }
            if let Some(src) = src {
                children.entry(src).or_default().push(dst);
                references.entry(src).or_default().push(pc);
            }
        }
        let dominates = |def: usize, use_pc: usize| {
            let mut pending = vec![use_pc];
            let mut seen = BTreeSet::new();
            while let Some(pc) = pending.pop() {
                if pc == def || !seen.insert(pc) {
                    continue;
                }
                if pc == 0 || predecessors[pc].is_empty() {
                    return false;
                }
                pending.extend(&predecessors[pc]);
            }
            true
        };
        let mut result = Self::default();
        for (root, value, local_pc) in roots {
            let Some(Ty::Inout(ty) | Ty::ReadOnly(ty)) = region.header.slots.get(root) else {
                continue;
            };
            if scalar(&layouts[ty]) {
                continue;
            }
            let Some(size) = width(layouts, ty) else { continue };
            let Some(&producer) = producers.get(value) else { continue };
            if uses[value] != 2 || !dominates(producer, local_pc) {
                continue;
            }
            let mut pending = vec![root];
            let mut chain = BTreeSet::new();
            let mut copies = BTreeMap::new();
            let mut comparisons = BTreeSet::new();
            let mut valid = true;
            'places: while let Some(place) = pending.pop() {
                let refs = references.get(place).map(Vec::as_slice).unwrap_or(&[]);
                if !chain.insert(place) || repeated.contains(place)
                    || uses[place] != refs.len() + 1
                    || refs.iter().any(|&pc| !dominates(defs[place], pc))
                {
                    valid = false;
                    break;
                }
                for &read_pc in refs {
                    let Op::Read(dst, _) = &region.steps[read_pc].op else { continue };
                    let dst = dst.as_str();
                    let dst_ty = layout_id(super::slot_type(region, dst));
                    if scalar(&layouts[dst_ty]) { continue; }
                    let Some(&[(equal_pc, other)]) = equalities.get(dst).map(Vec::as_slice) else {
                        valid = false;
                        break 'places;
                    };
                    if uses[dst] != 2 || uses[other] != 2 || !dominates(read_pc, equal_pc)
                        || dst_ty != layout_id(super::slot_type(region, other))
                        || !aggregate_reads.contains_key(other) || !dominates(producers[other], equal_pc)
                    {
                        valid = false;
                        break 'places;
                    }
                    copies.insert(dst, 2);
                    copies.insert(other, 2);
                    comparisons.insert(equal_pc);
                }
                pending.extend(children.get(place).into_iter().flatten());
            }
            if valid {
                result.roots.insert(root, size);
                result.places.extend(chain);
                result.values.insert(value, size);
                result.values.extend(copies);
                result.comparisons.extend(comparisons);
            }
        }
        result
    }
}
