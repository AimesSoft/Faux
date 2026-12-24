//! 仅基准模式启用。以首个绘制通道的开始、最终输出通道的结束为界。
use wgpu::*;

pub(super) struct Clock {
    set: QuerySet,
    resolve: Buffer,
    read: Buffer,
}

impl Clock {
    pub fn new(d: &Device) -> Self {
        let set = d.create_query_set(&QuerySetDescriptor {
            label: Some("frame"),
            ty: QueryType::Timestamp,
            count: 2,
        });
        let buffer = |usage| {
            d.create_buffer(&BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            set,
            resolve: buffer(BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC),
            read: buffer(BufferUsages::COPY_DST | BufferUsages::MAP_READ),
        }
    }

    pub fn stamp(&self, start: bool) -> RenderPassTimestampWrites<'_> {
        RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: start.then_some(0),
            end_of_pass_write_index: (!start).then_some(1),
        }
    }
    fn resolve(&self, encoder: &mut CommandEncoder) {
        encoder.resolve_query_set(&self.set, 0..2, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, 16);
    }
    pub fn milliseconds(&self, d: &Device, q: &Queue) -> Option<f64> {
        // 时间戳在绘制真正完成以后才落定，等完再读，否则拿到的是上一帧的结束时刻。
        d.poll(Maintain::Wait);
        let mut encoder = d.create_command_encoder(&Default::default());
        self.resolve(&mut encoder);
        q.submit(Some(encoder.finish()));
        let slice = self.read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        d.poll(Maintain::Wait);
        rx.recv().ok()?.ok()?;
        let bytes = slice.get_mapped_range();
        let t = bytemuck::cast_slice::<u8, u64>(&bytes);
        let elapsed = t[1].checked_sub(t[0]);
        drop(bytes);
        self.read.unmap();
        elapsed
            .filter(|v| *v > 0)
            .map(|v| v as f64 * q.get_timestamp_period() as f64 / 1_000_000.)
    }
}
