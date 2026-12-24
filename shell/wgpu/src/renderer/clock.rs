//! 仅基准模式启用。每个绘制通道记开始与结束，整帧以首个开始、最后结束为界。
use std::cell::RefCell;
use wgpu::*;

/// 一帧最多记几个通道，多出来的不计时。
const PASSES: u32 = 12;

pub(super) struct Clock {
    set: QuerySet,
    resolve: Buffer,
    read: Buffer,
    names: RefCell<Vec<&'static str>>,
}

impl Clock {
    pub fn new(d: &Device) -> Self {
        let set = d.create_query_set(&QuerySetDescriptor {
            label: Some("frame"),
            ty: QueryType::Timestamp,
            count: PASSES * 2,
        });
        let buffer = |usage| {
            d.create_buffer(&BufferDescriptor {
                label: None,
                size: PASSES as u64 * 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            set,
            resolve: buffer(BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC),
            read: buffer(BufferUsages::COPY_DST | BufferUsages::MAP_READ),
            names: Default::default(),
        }
    }

    pub fn begin(&self) {
        self.names.borrow_mut().clear();
    }

    pub fn stamp(&self, name: &'static str) -> Option<RenderPassTimestampWrites<'_>> {
        let mut names = self.names.borrow_mut();
        let i = names.len() as u32;
        (i < PASSES).then(|| {
            names.push(name);
            RenderPassTimestampWrites {
                query_set: &self.set,
                beginning_of_pass_write_index: Some(i * 2),
                end_of_pass_write_index: Some(i * 2 + 1),
            }
        })
    }

    /// 上一帧整帧与各通道的毫秒数。平铺架构的 GPU 会提前处理后面通道的顶点，
    /// 所以一个通道从前面的都结束时算起，各项之和就是整帧。
    pub fn milliseconds(&self, d: &Device, q: &Queue) -> Option<(f64, Vec<(&'static str, f64)>)> {
        let names = self.names.borrow();
        if names.is_empty() {
            return None;
        }
        let count = names.len();
        // 时间戳在绘制真正完成以后才落定，等完再读，否则拿到的是上一帧的结束时刻。
        d.poll(Maintain::Wait);
        let mut encoder = d.create_command_encoder(&Default::default());
        encoder.resolve_query_set(&self.set, 0..count as u32 * 2, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, count as u64 * 16);
        q.submit(Some(encoder.finish()));
        let slice = self.read.slice(..count as u64 * 16);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        d.poll(Maintain::Wait);
        rx.recv().ok()?.ok()?;
        let bytes = slice.get_mapped_range();
        let times: Vec<[u64; 2]> = bytemuck::cast_slice(&bytes).to_vec();
        drop(bytes);
        self.read.unmap();
        let span = |from: u64, to: u64| to.saturating_sub(from) as f64 * q.get_timestamp_period() as f64 / 1e6;
        let first = times.iter().map(|t| t[0]).min()?;
        let mut last = first;
        let passes = names
            .iter()
            .zip(&times)
            .map(|(name, t)| {
                let from = last;
                last = last.max(t[1]);
                (*name, span(from, t[1]))
            })
            .collect();
        (last > first).then_some((span(first, last), passes))
    }
}
