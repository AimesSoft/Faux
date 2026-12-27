//! 文件读取和解码只在表现线程进行。音频回调只读取不可变 PCM。
use super::{BLOCK, tone::Bus};
use lewton::inside_ogg::OggStreamReader;
use std::{
    collections::HashMap,
    fs::File,
    io::{Cursor, Read},
    path::PathBuf,
    sync::Arc,
};

pub(super) const VOICES: usize = 64;
const MAX_FILE: u64 = 16 << 20;
const MAX_FRAMES: usize = (64 << 20) / size_of::<[f32; 2]>();

#[derive(Debug, PartialEq)]
pub struct Sample {
    rate: u32,
    frames: Box<[[f32; 2]]>,
}

#[derive(Debug, Default)]
pub(crate) struct Bank {
    root: Option<PathBuf>,
    samples: HashMap<String, Arc<Sample>>,
    frames: usize,
}

impl Bank {
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        *self = Self {
            root,
            ..Self::default()
        };
    }

    pub fn root(&self) -> Option<PathBuf> {
        self.root.clone()
    }

    pub fn get(&self, path: &str) -> Option<Arc<Sample>> {
        self.samples.get(path).cloned()
    }

    pub fn load(&mut self, path: &str) -> bool {
        if self.samples.contains_key(path) {
            return true;
        }
        if !crate::assets::relative(path) || self.samples.len() >= 4096 {
            return false;
        }
        let Some(root) = self.root.as_deref() else {
            return false;
        };
        let Ok(file) = crate::renderer::asset_path(root, path) else {
            return false;
        };
        if !file.is_file() {
            return false;
        }
        let Ok(file) = File::open(file) else {
            return false;
        };
        let mut data = vec![];
        if file.take(MAX_FILE + 1).read_to_end(&mut data).is_err() || data.len() as u64 > MAX_FILE {
            return false;
        }
        let Some(sample) = decode(data, MAX_FRAMES - self.frames) else {
            return false;
        };
        self.frames += sample.frames.len();
        self.samples.insert(path.to_string(), Arc::new(sample));
        true
    }
}

fn decode(data: Vec<u8>, remaining: usize) -> Option<Sample> {
    let mut reader = OggStreamReader::new(Cursor::new(data)).ok()?;
    let rate = reader.ident_hdr.audio_sample_rate;
    let channels = reader.ident_hdr.audio_channels as usize;
    if !(1..=2).contains(&channels) || !(8000..=192000).contains(&rate) {
        return None;
    }
    let mut frames = Vec::new();
    let limit = remaining.min(rate as usize * 30);
    while let Some(packet) = reader.read_dec_packet_itl().ok()? {
        if reader.ident_hdr.audio_sample_rate != rate
            || reader.ident_hdr.audio_channels as usize != channels
            || frames.len() + packet.len() / channels > limit
        {
            return None;
        }
        for pair in packet.chunks_exact(channels) {
            frames.push([
                pair[0] as f32 / 32768.0,
                pair[channels - 1] as f32 / 32768.0,
            ]);
        }
    }
    if frames.is_empty() {
        return None;
    }
    Some(Sample {
        rate,
        frames: frames.into_boxed_slice(),
    })
}

pub(super) struct Voice {
    sample: Arc<Sample>,
    at: f64,
    step: f64,
    gains: [f32; 2],
}

impl Voice {
    pub fn new(sample: Arc<Sample>, output_rate: f32, loud: f32, rate: f32, pan: f32) -> Self {
        let step = sample.rate as f64 * rate as f64 / output_rate as f64;
        let gain = super::amplitude(loud);
        Self {
            sample,
            step,
            at: 0.0,
            gains: [gain * (1.0 - pan.max(0.0)), gain * (1.0 + pan.min(0.0))],
        }
    }

    /// 返回下一块是否还要混音。
    pub fn mix(&mut self, bus: &mut Bus) -> bool {
        let frames = &self.sample.frames;
        for i in 0..BLOCK {
            let index = self.at as usize;
            let Some(left) = frames.get(index) else {
                return false;
            };
            let right = frames.get(index + 1).unwrap_or(left);
            let t = self.at.fract() as f32;
            for side in 0..2 {
                bus.dry[side][i] +=
                    (left[side] + (right[side] - left[side]) * t) * self.gains[side];
            }
            self.at += self.step;
        }
        self.at < frames.len() as f64
    }
}
