//! 装载时根据冻结的调用表裁掉守卫改走外部入口的分支。
use super::{BTreeMap, BTreeSet, Image};
use faux_mid::ir::{FrameId, InlineFrame};

impl Image {
    pub(crate) fn selected_layouts(&self) -> BTreeMap<String, BTreeSet<String>> {
        self.shared
            .iter()
            .flat_map(|shared| &shared.enabled)
            .filter_map(|(region, &index)| {
                let layouts = &self.hosted[index].layouts;
                let names = layouts
                    .iter()
                    .filter(|(_, layout)| {
                        matches!(
                            layout,
                            faux_exec::abi::Layout::Record(_) | faux_exec::abi::Layout::Sum(_)
                        )
                    })
                    .map(|(id, _)| id.clone())
                    .collect::<BTreeSet<_>>();
                (!names.is_empty()).then(|| (region.clone(), names))
            })
            .collect()
    }

    pub(crate) fn selected_frames(
        &self,
        inlines: &mut BTreeMap<String, BTreeSet<String>>,
    ) -> Result<BTreeMap<String, Vec<InlineFrame>>, String> {
        let mut entries = BTreeMap::new();
        let Some(shared) = &self.shared else {
            return Ok(entries);
        };
        for (name, &index) in &shared.enabled {
            let lowering = &self.hosted[index];
            if lowering.frames.is_empty() {
                // 旧目录只保存无条件展开集合，不能据此重建调用次序与来源。
                if !lowering.inlined.is_empty() {
                    inlines.insert(name.clone(), lowering.inlined.clone());
                }
                if !lowering.inlined.is_empty() || !lowering.guards.is_empty() {
                    entries.insert(name.clone(), vec![]);
                }
                continue;
            }
            if lowering.frames.len() == 1 {
                continue;
            }
            let frames = active_frames(name, &lowering.frames, &shared.patched)?;
            if frames.len() > 1 {
                inlines.insert(
                    name.clone(),
                    frames.iter().skip(1).map(|f| f.region.clone()).collect(),
                );
                entries.insert(name.clone(), frames);
            }
        }
        Ok(entries)
    }
}

fn active_frames(
    entry: &str,
    frames: &[InlineFrame],
    patched: &BTreeSet<String>,
) -> Result<Vec<InlineFrame>, String> {
    let mut positions = vec![];
    let mut active = vec![];
    for (index, original) in frames.iter().enumerate() {
        let mut frame = original.clone();
        match &mut frame.caller {
            None if index == 0 && frame.region == entry => {}
            Some(call) => {
                let parent = positions
                    .get(call.frame.0 as usize)
                    .ok_or_else(|| format!("区域 {entry} 的展开帧 {index} 缺少调用者"))?;
                match parent {
                    Some(id) if !patched.contains(&frame.region) => call.frame = *id,
                    _ => {
                        positions.push(None);
                        continue;
                    }
                }
            }
            _ => return Err(format!("区域 {entry} 的展开帧 {index} 入口不符")),
        }
        positions.push(Some(FrameId(active.len() as u32)));
        active.push(frame);
    }
    Ok(active)
}

#[test]
fn a_guard_detaches_descendants_and_renumbers_later_callers() {
    use faux_exec::ir::Site;
    use faux_mid::ir::Caller;
    let frame = |region: &str, parent: Option<u32>| InlineFrame {
        region: region.into(),
        owner: None,
        layer: false,
        caller: parent.map(|id| Caller {
            frame: FrameId(id),
            site: Site {
                node: region.into(),
                ordinal: id,
            },
        }),
    };
    let original = [
        frame("top", None),
        frame("changed", Some(0)),
        frame("leaf", Some(1)),
        frame("kept", Some(0)),
        frame("leaf", Some(3)),
    ];
    let active = active_frames("top", &original, &BTreeSet::from(["changed".into()])).unwrap();
    assert_eq!(active.len(), 3);
    assert_eq!(active[1].region, "kept");
    let caller = active[2].caller.as_ref().unwrap();
    assert_eq!(caller.frame, FrameId(1));
    assert_eq!(caller.site.ordinal, 3);
}
