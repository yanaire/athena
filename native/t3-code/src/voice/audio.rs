//! Capture opens devices only after a user gesture. The device thread
//! downmixes and resamples to the 16 kHz mono input the T3 host expects.
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use tokio::sync::mpsc;
pub type AudioBlock = Result<Vec<f32>, String>;

pub fn microphones() -> Result<Vec<String>> {
    Ok(cpal::default_host()
        .input_devices()?
        .filter_map(|d| d.name().ok())
        .collect())
}
struct Resampler {
    channels: usize,
    rate: f64,
    position: f64,
    previous: f32,
    started: bool,
}
impl Resampler {
    fn feed<T: Sample>(&mut self, frames: &[T]) -> Vec<f32>
    where
        f32: FromSample<T>,
    {
        let mut output = Vec::with_capacity(frames.len() / self.channels + 1);
        for frame in frames.chunks_exact(self.channels) {
            let value =
                frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / self.channels as f32;
            if !self.started {
                self.previous = value;
                self.started = true;
            }
            while self.position < 1.0 {
                let sample = self.previous + (value - self.previous) * self.position as f32;
                output.push(if sample.is_finite() {
                    sample.clamp(-1., 1.)
                } else {
                    0.
                });
                self.position += self.rate / 16000.;
            }
            self.position -= 1.;
            self.previous = value;
        }
        output
    }
}

pub struct Microphone {
    _stream: Stream,
    level: Arc<AtomicU32>,
    overrun: Arc<AtomicBool>,
}
impl Microphone {
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
    pub fn lost(&self) -> bool {
        self.overrun.load(Ordering::Relaxed)
    }
}
fn capture<T: SizedSample>(
    device: Device,
    config: &StreamConfig,
    blocks: mpsc::Sender<AudioBlock>,
) -> Result<Microphone>
where
    f32: FromSample<T>,
{
    let level = Arc::new(AtomicU32::default());
    let meter = level.clone();
    let overrun = Arc::new(AtomicBool::default());
    let full = overrun.clone();
    let mut resampler = Resampler {
        channels: config.channels as usize,
        rate: config.sample_rate.0 as f64,
        position: 0.,
        previous: 0.,
        started: false,
    };
    let errors = blocks.clone();
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _| {
            let audio = resampler.feed(data);
            let peak = audio.iter().fold(0f32, |v, s| v.max(s.abs()));
            meter.store(peak.to_bits(), Ordering::Relaxed);
            if !audio.is_empty() && blocks.try_send(Ok(audio)).is_err() {
                full.store(true, Ordering::Relaxed);
            }
        },
        move |_| {
            let _ = errors.try_send(Err("마이크 연결이 끊어졌습니다.".into()));
        },
        None,
    )?;
    stream.play()?;
    Ok(Microphone {
        _stream: stream,
        level,
        overrun,
    })
}
pub fn start(preferred: &[String], blocks: mpsc::Sender<AudioBlock>) -> Result<Microphone> {
    let host = cpal::default_host();
    let mut devices: Vec<_> = host.input_devices()?.collect();
    let device = preferred
        .iter()
        .find_map(|name| {
            let i = devices
                .iter()
                .position(|d| d.name().ok().as_ref() == Some(name))?;
            Some(devices.swap_remove(i))
        })
        .or_else(|| host.default_input_device())
        .context("사용할 수 있는 마이크가 없습니다.")?;
    let config = device
        .default_input_config()
        .context("마이크 사용 권한과 시스템 입력 장치를 확인하세요.")?;
    let settings = config.config();
    ensure!(
        settings.channels > 0 && settings.sample_rate.0 > 0,
        "마이크 형식을 확인하세요."
    );
    match config.sample_format() {
        SampleFormat::F32 => capture::<f32>(device, &settings, blocks),
        SampleFormat::I16 => capture::<i16>(device, &settings, blocks),
        SampleFormat::I32 => capture::<i32>(device, &settings, blocks),
        SampleFormat::U16 => capture::<u16>(device, &settings, blocks),
        SampleFormat::F64 => capture::<f64>(device, &settings, blocks),
        _ => bail!("지원하지 않는 마이크 형식입니다."),
    }
}

#[derive(Default)]
struct Playback {
    audio: Vec<f32>,
    position: f64,
    paused: bool,
    failed: bool,
}
pub struct Speaker {
    _output: Stream,
    state: Arc<Mutex<Playback>>,
}
impl Speaker {
    pub fn new(speed: f32) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("출력 장치를 찾지 못했습니다.")?;
        let config = device.default_output_config()?;
        let settings = config.config();
        match config.sample_format() {
            SampleFormat::F32 => Self::output::<f32>(device, &settings, speed),
            SampleFormat::I16 => Self::output::<i16>(device, &settings, speed),
            SampleFormat::I32 => Self::output::<i32>(device, &settings, speed),
            SampleFormat::U16 => Self::output::<u16>(device, &settings, speed),
            SampleFormat::F64 => Self::output::<f64>(device, &settings, speed),
            _ => bail!("지원하지 않는 재생 형식입니다."),
        }
    }
    fn output<T: SizedSample + FromSample<f32>>(
        device: Device,
        config: &StreamConfig,
        speed: f32,
    ) -> Result<Self> {
        let state = Arc::new(Mutex::new(Playback::default()));
        let data = state.clone();
        let error = state.clone();
        let channels = config.channels as usize;
        let step = 24000. * f64::from(speed) / config.sample_rate.0 as f64;
        let output = device.build_output_stream(
            config,
            move |dst: &mut [T], _| {
                let Ok(mut reader) = data.try_lock() else {
                    dst.fill(T::from_sample(0.));
                    return;
                };
                for frame in dst.chunks_exact_mut(channels) {
                    let pos = reader.position as usize;
                    let mut sample = 0.;
                    if !reader.paused
                        && let Some(a) = reader.audio.get(pos)
                    {
                        let b = reader.audio.get(pos + 1).unwrap_or(a);
                        sample = a + (b - a) * reader.position.fract() as f32;
                        reader.position += step;
                    }
                    frame.fill(T::from_sample(sample));
                }
            },
            move |_| {
                if let Ok(mut state) = error.lock() {
                    state.failed = true;
                }
            },
            None,
        )?;
        output.play()?;
        Ok(Self {
            _output: output,
            state,
        })
    }
    pub fn extend(&self, block: Vec<f32>) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            state.audio.len() + block.len() <= 24_000 * 60 * 30,
            "한 번에 최대 30분까지 재생할 수 있습니다."
        );
        state.audio.extend(block);
        Ok(())
    }
    pub fn progress(&self) -> (f64, f64, bool, bool) {
        let p = self.state.lock().unwrap();
        (
            p.position / 24000.,
            p.audio.len() as f64 / 24000.,
            p.paused,
            p.failed,
        )
    }
    pub fn pause(&self, paused: bool) {
        self.state.lock().unwrap().paused = paused;
    }
    pub fn seek(&self, position: f64) {
        let mut p = self.state.lock().unwrap();
        p.position = (position * 24000.).clamp(0., p.audio.len() as f64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channels_and_sample_time_are_independent_of_callback_boundaries() {
        let mut resample = Resampler {
            channels: 2,
            rate: 44100.,
            position: 0.,
            previous: 0.,
            started: false,
        };
        let frames = [0.75f32, -0.25].repeat(44100);
        let out: Vec<_> = frames.chunks(118).flat_map(|v| resample.feed(v)).collect();
        assert!(out.len().abs_diff(16000) <= 1);
        assert!(out.iter().all(|s| *s == 0.25));
    }
}
