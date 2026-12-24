//! 离线录音：每帧合成恰好这一帧长度的声音，同样的命令得到同样的样本。

use super::{Command, Control, RATE, Synth, channel};
use std::io::{self, Write};
use std::path::Path;

pub struct Recorder {
    control: Control,
    synth: Synth,
    seconds: f64,
    samples: Vec<f32>,
}

impl Default for Recorder {
    fn default() -> Self {
        let (control, synth) = channel(RATE as f32);
        Self { control, synth, seconds: 0.0, samples: vec![] }
    }
}

impl Recorder {
    pub fn frame(&mut self, commands: &[Command], seconds: f64) {
        self.control.frame(commands);
        self.seconds += seconds;
        let end = (self.seconds * f64::from(RATE)).round() as usize * 2;
        let start = self.samples.len();
        self.samples.resize(end.max(start), 0.0);
        self.synth.render(&mut self.samples[start..]);
    }

    /// 左右交错的样本。
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// 写成 48 kHz、24 位、立体声 WAV。
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let size = self.samples.len() as u32 * 3;
        let mut out = io::BufWriter::new(std::fs::File::create(path)?);
        out.write_all(b"RIFF")?;
        out.write_all(&(36 + size).to_le_bytes())?;
        out.write_all(b"WAVEfmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        for word in [1u16, 2] {
            out.write_all(&word.to_le_bytes())?;
        }
        out.write_all(&RATE.to_le_bytes())?;
        out.write_all(&(RATE * 6).to_le_bytes())?;
        for word in [6u16, 24] {
            out.write_all(&word.to_le_bytes())?;
        }
        out.write_all(b"data")?;
        out.write_all(&size.to_le_bytes())?;
        for x in &self.samples {
            let word = (x.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            out.write_all(&word.to_le_bytes()[..3])?;
        }
        out.flush()
    }
}
