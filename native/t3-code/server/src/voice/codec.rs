use super::*;
use std::io::Cursor;
use symphonia::core::{
    audio::SampleBuffer, codecs::DecoderOptions, formats::FormatOptions, io::MediaSourceStream,
    meta::MetadataOptions, probe::Hint,
};

pub const RATE: u32 = 24_000;
pub fn wav(samples: &[f32], rate: u32) -> Result<Vec<u8>> {
    let mut data = Cursor::new(Vec::with_capacity(44 + samples.len() * 2));
    let mut writer = hound::WavWriter::new(
        &mut data,
        hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for sample in samples {
        writer.write_sample(to_i16(*sample))?;
    }
    writer.finalize()?;
    Ok(data.into_inner())
}
fn to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

pub fn mp3(samples: &[f32]) -> Result<Vec<u8>> {
    use mp3lame_encoder::{Bitrate, Builder, FlushGap, MonoPcm, max_required_buffer_size};
    let mut encoder = Builder::new()
        .context("Could not allocate encoder")?
        .with_num_channels(1)?
        .with_sample_rate(RATE)?
        .with_output_sample_rate(std::num::NonZeroU32::new(RATE))?
        .with_brate(Bitrate::Kbps64)?
        .with_to_write_vbr_tag(false)?
        .build()?;
    let input: Vec<_> = samples.iter().copied().map(to_i16).collect();
    let mut data = Vec::with_capacity(max_required_buffer_size(input.len()) + 8192);
    encoder.encode_to_vec(MonoPcm(&input), &mut data)?;
    encoder.flush_to_vec::<FlushGap>(&mut data)?;
    Ok(data)
}

pub fn convert(input: &[f32], rate: u32, output: u32) -> Result<Vec<f32>> {
    ensure!(
        (8000..=192000).contains(&rate) && (8000..=192000).contains(&output) && !input.is_empty(),
        "Invalid audio format"
    );
    let length = input.len() * output as usize / rate as usize;
    ensure!(length <= output as usize * 5 * 60, "Audio too long");
    let step = rate as f64 / output as f64;
    let mut out = Vec::with_capacity(length);
    let mut gain = 1.0f32;
    for i in 0..length {
        let pos = i as f64 * step;
        let j = pos as usize;
        let fraction = (pos - j as f64) as f32;
        let a = input[j];
        let b = input.get(j + 1).copied().unwrap_or(a);
        let value = a + (b - a) * fraction;
        if value.abs() * gain > 0.985 {
            gain = 0.985 / value.abs();
        }
        out.push(if value.is_finite() { value * gain } else { 0.0 });
        gain += (1.0 - gain) * 0.0005;
    }
    Ok(out)
}
pub fn raw(data: &[u8], rate: u32, channels: usize) -> Result<Vec<f32>> {
    ensure!(
        matches!(channels, 1..=8) && data.len().is_multiple_of(channels * 2),
        "Invalid PCM response"
    );
    let samples: Vec<_> = data
        .chunks_exact(channels * 2)
        .map(|bytes| {
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|s| i16::from_le_bytes(*s) as f32 / 32768.0)
                .sum::<f32>()
                / channels as f32
        })
        .collect();
    convert(&samples, rate, RATE)
}
pub fn decode(bytes: Vec<u8>) -> Result<(Vec<f32>, u32)> {
    let media = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            media,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )?
        .format;
    let track = format.default_track().context("Missing speech track")?;
    let id = track.id;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let mut samples = Vec::new();
    let mut rate = 0;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != id {
            continue;
        }
        let buffer = decoder.decode(&packet)?;
        let spec = *buffer.spec();
        let channels = spec.channels.count();
        ensure!(
            matches!(channels, 1..=8)
                && (8000..=192000).contains(&spec.rate)
                && (rate == 0 || spec.rate == rate),
            "Invalid speech format"
        );
        rate = spec.rate;
        ensure!(
            buffer.capacity() <= 1_048_576 && samples.len() + buffer.frames() <= 8_000_000,
            "Speech response too large"
        );
        let mut interleaved = SampleBuffer::<f32>::new(buffer.capacity() as u64, spec);
        interleaved.copy_interleaved_ref(buffer);
        samples.extend(
            interleaved
                .samples()
                .chunks_exact(channels)
                .map(|s| s.iter().sum::<f32>() / channels as f32),
        );
    }
    ensure!(!samples.is_empty(), "Speech contained no audio");
    Ok((samples, rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_mp3_and_wav_round_trip() {
        let speech: Vec<_> = (0..16000)
            .map(|n| (n as f32 * 440. * std::f32::consts::TAU / 16000.).sin() * 0.4)
            .collect();
        let (pcm, rate) = decode(wav(&speech, 16000).unwrap()).unwrap();
        assert_eq!(rate, 16000);
        let converted = convert(&pcm, rate, RATE).unwrap();
        let encoded = mp3(&converted).unwrap();
        let (decoded, actual) = decode(encoded).unwrap();
        assert_eq!(actual, RATE);
        assert!(decoded.len().abs_diff(RATE as usize) < 2400);
        assert!(decoded.iter().any(|s| s.abs() > 0.1));
    }
}
