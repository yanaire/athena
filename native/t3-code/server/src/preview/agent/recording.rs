//! The screencast emits changed frames only. Keep a variable frame rate
//! and preserve their presentation times, including a static final frame.
use super::*;
use axum::body::Bytes;
use mp4::{AvcConfig, Mp4Config, Mp4Sample, Mp4Writer};
use openh264::{
    OpenH264API,
    encoder::{BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod},
    formats::{RgbSliceU8, YUVBuffer},
};
use std::time::Instant;
use tempfile::NamedTempFile;
use tokio::sync::mpsc;

const MAX_BYTES: u64 = 50 * 1024 * 1024;
pub(super) struct Capture {
    stop: tokio_util::sync::DropGuard,
    output: tokio::task::JoinHandle<Result<NamedTempFile>>,
    started: String,
}
fn frame(data: &[u8], dimensions: &mut Option<(u32, u32)>) -> Result<YUVBuffer> {
    let image = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)?;
    let (fw, fh) = (image.width(), image.height());
    let (w, h) = *dimensions.get_or_insert_with(|| {
        let ratio = (1920. / fw as f64).min(1080. / fh as f64).min(1.);
        (
            ((fw as f64 * ratio).round() as u32 & !1).max(16),
            ((fh as f64 * ratio).round() as u32 & !1).max(16),
        )
    });
    let rgb = if fw == w && fh == h {
        image.into_rgb8()
    } else {
        let fit = image
            .resize(w, h, image::imageops::FilterType::Triangle)
            .into_rgb8();
        let mut canvas = image::RgbImage::new(w, h);
        image::imageops::replace(
            &mut canvas,
            &fit,
            ((w - fit.width()) / 2).into(),
            ((h - fit.height()) / 2).into(),
        );
        canvas
    };
    Ok(YUVBuffer::from_rgb8_source(RgbSliceU8::new(
        rgb.as_raw(),
        (w as usize, h as usize),
    )))
}
fn mux(
    mut rx: mpsc::Receiver<(u64, Bytes)>,
    path: &std::path::Path,
    fps: u32,
    start: Instant,
) -> Result<NamedTempFile> {
    let options = EncoderConfig::new()
        .bitrate(BitRate::from_bps(4_000_000))
        .max_frame_rate(FrameRate::from_hz(fps as f32))
        .intra_frame_period(IntraFramePeriod::from_num_frames(fps * 3))
        .complexity(Complexity::Low)
        .num_threads(2);
    let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), options)?;
    let temp = NamedTempFile::new_in(path)?;
    let mut writer = Mp4Writer::write_start(
        temp,
        &Mp4Config {
            major_brand: "isom".parse()?,
            minor_version: 512,
            compatible_brands: vec![
                "isom".parse()?,
                "iso2".parse()?,
                "avc1".parse()?,
                "mp41".parse()?,
            ],
            timescale: 1000,
        },
    )?;
    let mut dimensions = None;
    let mut estimated = 0u64;
    let mut pending: Option<Mp4Sample> = None;
    while let Some((timestamp, frame_data)) = rx.blocking_recv() {
        let yuv = frame(&frame_data, &mut dimensions)?;
        let bitstream = encoder.encode(&yuv)?;
        let mut data = Vec::new();
        let (mut sps, mut pps) = (Vec::new(), Vec::new());
        let mut key = false;
        for i in 0..bitstream.num_layers() {
            let layer = bitstream.layer(i).context("Missing video layer")?;
            for j in 0..layer.nal_count() {
                let packet = layer.nal_unit(j).context("Invalid video frame")?;
                let nal = packet
                    .strip_prefix(&[0, 0, 0, 1])
                    .or_else(|| packet.strip_prefix(&[0, 0, 1]))
                    .context("Malformed H.264 stream")?;
                let ty = nal.first().context("Empty video packet")? & 31;
                match ty {
                    7 => sps = nal.to_vec(),
                    8 => pps = nal.to_vec(),
                    _ => {
                        key |= ty == 5;
                        data.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                        data.extend_from_slice(nal);
                    }
                }
            }
        }
        if data.is_empty() {
            continue;
        }
        if estimated + data.len() as u64 + 64 * 1024 > MAX_BYTES {
            break;
        }
        estimated += data.len() as u64 + 40;
        let time = if let Some(mut last) = pending.take() {
            let time = timestamp.max(last.start_time + 1);
            last.duration = (time - last.start_time) as u32;
            writer.write_sample(1, &last)?;
            time
        } else {
            let (w, h) = dimensions.context("Empty preview")?;
            ensure!(
                sps.len() >= 4 && !pps.is_empty() && key,
                "Recording is missing its first keyframe"
            );
            writer.add_track(
                &AvcConfig {
                    width: w as u16,
                    height: h as u16,
                    seq_param_set: sps,
                    pic_param_set: pps,
                }
                .into(),
            )?;
            0
        };
        pending = Some(Mp4Sample {
            start_time: time,
            duration: 1,
            rendering_offset: 0,
            is_sync: key,
            bytes: data.into(),
        });
    }
    let mut last = pending.context("No preview frames recorded")?;
    last.duration = (start.elapsed().as_millis() as u64)
        .saturating_sub(last.start_time)
        .clamp(u64::from(1000 / fps), u32::MAX.into()) as u32;
    writer.write_sample(1, &last)?;
    writer.write_end()?;
    let result = writer.into_writer();
    ensure!(
        result.as_file().metadata()?.len() <= MAX_BYTES,
        "Recording exceeded 50 MiB"
    );
    Ok(result)
}

pub(super) async fn start(turn: &Turn, tab: &Arc<Tab>) -> Result<Value> {
    let fps = if profiles(&turn.host)?["recordingFrameRate"] == 60 {
        60
    } else {
        30
    };
    let registry = &turn.host.preview;
    if let Some(capture) = lock(&registry.agents)
        .get(&turn.run)
        .and_then(|s| s.captures.get(&tab.key))
    {
        return Ok(
            json!({"tabId":tab.key,"recording":true,"startedAt":capture.started,"maxSizeBytes":MAX_BYTES}),
        );
    }
    let path = artifacts(&turn.host)?;
    let mut frames = viewer::frames(tab, 1920, 1080, 88).await?;
    let start = Instant::now();
    let started = now();
    let (tx, rx) = mpsc::channel(3);
    let output = tokio::task::spawn_blocking(move || mux(rx, &path, fps, start));
    let stop = lock(&tab.data).control_lost.child_token();
    let cancel = stop.clone();
    let closed = tab.closed.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs_f64(1. / fps as f64));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        frames.mark_changed();
        loop {
            tokio::select! {
                biased;
                _=cancel.cancelled()=>return,
                _=closed.cancelled()=>return,
                _=tx.closed()=>return,
                _=tick.tick()=>{
                    if start.elapsed()>=Duration::from_secs(3600){return;}
                    if frames.has_changed().unwrap_or(false)&&tx.capacity()>0&&let Some(bytes)=frames.borrow_and_update().clone(){
                        let _=tx.try_send((start.elapsed().as_millis() as u64,bytes));
                    }
                }
            }
        }
    });
    let mut sessions = lock(&registry.agents);
    let session = sessions.get_mut(&turn.run).context("Turn ended")?;
    ensure!(session.captures.len() < 3, "Stop another recording first");
    session.captures.insert(
        tab.key.clone(),
        Capture {
            stop: stop.drop_guard(),
            output,
            started: started.clone(),
        },
    );
    Ok(json!({"tabId":tab.key,"recording":true,"startedAt":started,"maxSizeBytes":MAX_BYTES}))
}
pub(super) async fn stop(turn: &Turn, tab: &Tab) -> Result<Value> {
    let Capture { stop, output, .. } = lock(&turn.host.preview.agents)
        .get_mut(&turn.run)
        .and_then(|s| s.captures.remove(&tab.key))
        .context("No recording for this tab")?;
    drop(stop);
    let file = output.await??;
    let key = id();
    let path = artifacts(&turn.host)?.join(format!("recording-{key}.mp4"));
    let saved = file.persist_noclobber(&path)?;
    Ok(
        json!({"id":key,"tabId":tab.key,"path":path,"mimeType":"video/mp4","sizeBytes":saved.metadata()?.len(),"createdAt":now()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_is_decodable_and_preserves_pauses() -> Result<()> {
        use openh264::{decoder::Decoder, formats::YUVSource};
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel(4);
        for (timestamp, w, h, color) in [
            (0, 321, 161, 60),
            (450, 321, 161, 120),
            (670, 220, 330, 250),
        ] {
            let mut buf = Vec::new();
            let image = image::RgbImage::from_pixel(w, h, image::Rgb([color, 120, 170]));
            image::codecs::jpeg::JpegEncoder::new(&mut buf).encode_image(&image)?;
            tx.blocking_send((timestamp, buf.into()))?;
        }
        drop(tx);
        let file = mux(rx, dir.path(), 30, Instant::now())?;
        let mut reader =
            mp4::Mp4Reader::read_header(file.reopen()?, file.as_file().metadata()?.len())?;
        let track = &reader.tracks()[&1];
        assert_eq!((track.width(), track.height()), (320, 160));
        assert!(reader.duration() >= Duration::from_millis(670));
        let mut src = Vec::new();
        for block in [
            track.sequence_parameter_set()?,
            track.picture_parameter_set()?,
        ] {
            src.extend_from_slice(&[0, 0, 0, 1]);
            src.extend_from_slice(block);
        }
        let mut decoder = Decoder::new()?;
        let mut decoded = 0;
        for number in 1..=3 {
            let sample = reader.read_sample(1, number)?.unwrap();
            let mut buf = &sample.bytes[..];
            if number == 1 {
                assert!(sample.is_sync);
                assert_eq!(sample.duration, 450);
            }
            while !buf.is_empty() {
                let n = u32::from_be_bytes(buf[..4].try_into()?) as usize;
                src.extend_from_slice(&[0, 0, 0, 1]);
                src.extend_from_slice(&buf[4..4 + n]);
                buf = &buf[4 + n..];
            }
            if let Some(image) = decoder.decode(&src)? {
                assert_eq!(image.dimensions(), (320, 160));
                decoded += 1;
            }
            src.clear();
        }
        assert!(decoded >= 1);
        Ok(())
    }
}
