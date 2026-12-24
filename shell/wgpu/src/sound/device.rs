//! 桌面声卡输出。跟随系统默认设备；没有设备或没有编入声卡支持时安静地继续。

use super::Player;
use std::sync::Arc;

#[cfg(all(feature = "sound", not(target_os = "linux")))]
use cpal;
#[cfg(all(feature = "alsa", target_os = "linux"))]
use cpal_alsa as cpal;

#[cfg(not(any(all(feature = "sound", not(target_os = "linux")), all(feature = "alsa", target_os = "linux"))))]
pub(super) fn start(_: Arc<Player>) {}

#[cfg(any(all(feature = "sound", not(target_os = "linux")), all(feature = "alsa", target_os = "linux")))]
pub(super) use output::start;

#[cfg(any(all(feature = "sound", not(target_os = "linux")), all(feature = "alsa", target_os = "linux")))]
mod output {
    use super::{Arc, Player, cpal};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{Error, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
    use std::sync::mpsc::{SyncSender, sync_channel};
    use std::thread;
    use std::time::Duration;

    /// 打开声卡可能要几百毫秒，放在单独的线程上，不耽误画面。设备断开后每隔两秒再试。
    pub fn start(player: Arc<Player>) {
        let run = move || {
            let mut told = false;
            loop {
                let (lost, wait) = sync_channel(1);
                match open(&player, lost) {
                    // 声音流活到出错为止。
                    Ok(_stream) => {
                        told = false;
                        let _ = wait.recv();
                    }
                    Err(error) if !told => {
                        eprintln!("faux-wgpu: 没有打开声音输出，继续静音运行：{error}");
                        told = true;
                    }
                    Err(_) => {}
                }
                thread::sleep(Duration::from_secs(2));
            }
        };
        if let Err(error) = thread::Builder::new().name("sound".into()).spawn(run) {
            eprintln!("faux-wgpu: 没有打开声音输出，继续静音运行：{error}");
        }
    }

    fn open(player: &Arc<Player>, lost: SyncSender<()>) -> Result<Stream, Error> {
        let device = cpal::default_host().default_output_device().ok_or(ErrorKind::DeviceNotAvailable)?;
        let config = device.default_output_config()?;
        let build = match config.sample_format() {
            SampleFormat::F32 => stream::<f32>,
            SampleFormat::F64 => stream::<f64>,
            SampleFormat::I16 => stream::<i16>,
            SampleFormat::U16 => stream::<u16>,
            SampleFormat::I24 => stream::<cpal::I24>,
            SampleFormat::I32 => stream::<i32>,
            _ => return Err(ErrorKind::UnsupportedConfig.into()),
        };
        player.set_rate(config.sample_rate() as f32);
        let stream = build(&device, config.into(), Arc::clone(player), lost)?;
        stream.play()?;
        Ok(stream)
    }

    fn stream<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: StreamConfig,
        player: Arc<Player>,
        lost: SyncSender<()>,
    ) -> Result<Stream, Error> {
        let channels = usize::from(config.channels).max(1);
        let mut buffer = vec![0.0f32; 256 * channels];
        device.build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                for out in out.chunks_mut(buffer.len()) {
                    let part = &mut buffer[..out.len()];
                    player.render(part, channels);
                    for (to, from) in out.iter_mut().zip(part) {
                        *to = T::from_sample(*from);
                    }
                }
            },
            move |error: Error| {
                // 换了默认设备会自动改道，偶尔欠载也会自己恢复；其余错误重新打开。
                if matches!(error.kind(), ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated) {
                    let _ = lost.try_send(());
                }
            },
            None,
        )
    }
}
