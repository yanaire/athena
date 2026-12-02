//! Bounded, metadata-free images for native model requests.

use crate::EngineError;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::codecs::{jpeg::JpegEncoder, png::PngEncoder};
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageError, ImageFormat, ImageReader, Limits,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fmt, io::Cursor};

pub const MAX_INPUT_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_INPUT_IMAGE_SIDE: u32 = 8192;
pub const MAX_INPUT_IMAGE_PIXELS: u64 = 16_000_000;
pub const MAX_NORMALIZED_LONG_SIDE: u32 = 2048;
pub const MAX_ENCODED_IMAGE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_IMAGES_PER_RUN: usize = 2;

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_MIME: &str = "image/png";
const JPEG_MIME: &str = "image/jpeg";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ImagePart {
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub sha256: String,
    // Provider adapters carry this field on the wire. Generic serialization is metadata-only.
    #[serde(skip)]
    base64_data: String,
}

impl ImagePart {
    pub fn base64_data(&self) -> &str {
        &self.base64_data
    }

    pub fn to_data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime_type, self.base64_data)
    }

    pub fn validate_payload(&self) -> Result<(), EngineError> {
        if self.base64_data.len() > MAX_ENCODED_IMAGE_BYTES.div_ceil(3) * 4 {
            return Err(image_too_large());
        }
        let bytes = STANDARD
            .decode(&self.base64_data)
            .map_err(|_| invalid_image())?;
        if bytes.len() > MAX_ENCODED_IMAGE_BYTES {
            return Err(image_too_large());
        }
        let format = match (self.mime_type.as_str(), bytes.as_slice()) {
            (PNG_MIME, bytes) if bytes.starts_with(PNG_MAGIC) => ImageFormat::Png,
            (JPEG_MIME, [0xff, 0xd8, 0xff, ..]) => ImageFormat::Jpeg,
            _ => return Err(invalid_image()),
        };
        let (width, height) = image_reader(&bytes, format, MAX_NORMALIZED_LONG_SIDE)
            .into_dimensions()
            .map_err(decode_error)?;
        if width == 0
            || height == 0
            || (width, height) != (self.width, self.height)
            || self.sha256 != image_digest(&bytes)
        {
            return Err(invalid_image());
        }
        Ok(())
    }
}

impl fmt::Debug for ImagePart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImagePart")
            .field("mime_type", &self.mime_type)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("sha256", &self.sha256)
            .field(
                "base64_data",
                &format_args!("[redacted {} bytes]", self.base64_data.len()),
            )
            .finish()
    }
}

pub struct NormalizedImage {
    pub mime_type: &'static str,
    pub width: u32,
    pub height: u32,
    pub sha256: String,
    encoded: Vec<u8>,
}

impl NormalizedImage {
    pub fn to_base64(&self) -> String {
        STANDARD.encode(&self.encoded)
    }

    pub fn to_data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime_type, self.to_base64())
    }

    pub fn into_image_part(self) -> ImagePart {
        let base64_data = self.to_base64();
        ImagePart {
            mime_type: self.mime_type.into(),
            width: self.width,
            height: self.height,
            sha256: self.sha256,
            base64_data,
        }
    }
}

impl fmt::Debug for NormalizedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NormalizedImage")
            .field("mime_type", &self.mime_type)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("sha256", &self.sha256)
            .field(
                "encoded",
                &format_args!("[redacted {} bytes]", self.encoded.len()),
            )
            .finish()
    }
}

pub fn validate_images_per_turn<T>(images: &[T]) -> Result<(), EngineError> {
    if images.len() > MAX_IMAGES_PER_RUN {
        return Err(EngineError::new(
            "too_many_images",
            "A native run accepts at most two images.",
        ));
    }
    Ok(())
}

pub fn normalize_image(bytes: &[u8]) -> Result<NormalizedImage, EngineError> {
    if bytes.len() > MAX_INPUT_IMAGE_BYTES {
        return Err(image_too_large());
    }
    let format = match bytes {
        [0xff, 0xd8, 0xff, ..] => ImageFormat::Jpeg,
        bytes if bytes.starts_with(PNG_MAGIC) => {
            let Some([0, 0, 0, 13, b'I', b'H', b'D', b'R', dimensions @ ..]) = bytes.get(8..24)
            else {
                return Err(invalid_image());
            };
            let width = u32::from_be_bytes(dimensions[..4].try_into().unwrap());
            let height = u32::from_be_bytes(dimensions[4..].try_into().unwrap());
            check_dimensions(width, height)?;
            ImageFormat::Png
        }
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => {
            check_webp_chunks(bytes)?;
            ImageFormat::WebP
        }
        _ => {
            return Err(EngineError::new(
                "unsupported_image_format",
                "Image input must be PNG, JPEG or WebP.",
            ));
        }
    };

    let reader = image_reader(bytes, format, MAX_INPUT_IMAGE_SIDE);
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;

    let orientation = if format == ImageFormat::Jpeg {
        decoder.orientation().map_err(decode_error)?
    } else {
        Orientation::NoTransforms
    };
    let mut pixels = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    pixels.apply_orientation(orientation);
    if pixels.width().max(pixels.height()) > MAX_NORMALIZED_LONG_SIDE {
        pixels = pixels.resize(
            MAX_NORMALIZED_LONG_SIDE,
            MAX_NORMALIZED_LONG_SIDE,
            FilterType::Lanczos3,
        );
    }
    let (width, height) = (pixels.width(), pixels.height());
    let (mime_type, encoded) = encode_pixels(pixels, format)?;
    Ok(NormalizedImage {
        mime_type,
        width,
        height,
        sha256: image_digest(&encoded),
        encoded,
    })
}

fn image_reader(bytes: &[u8], format: ImageFormat, max_side: u32) -> ImageReader<Cursor<&[u8]>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    // PNG permits up to eight decoded bytes per pixel plus decoder working space.
    limits.max_alloc = Some(MAX_INPUT_IMAGE_PIXELS * 8 + MAX_INPUT_IMAGE_BYTES as u64);
    reader.limits(limits);
    reader
}

fn image_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn check_dimensions(width: u32, height: u32) -> Result<(), EngineError> {
    if width == 0 || height == 0 {
        return Err(invalid_image());
    }
    if width > MAX_INPUT_IMAGE_SIDE
        || height > MAX_INPUT_IMAGE_SIDE
        || u64::from(width) * u64::from(height) > MAX_INPUT_IMAGE_PIXELS
    {
        return Err(image_too_large());
    }
    Ok(())
}

fn check_webp_chunks(bytes: &[u8]) -> Result<(), EngineError> {
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if riff_size != bytes.len() - 8 {
        return Err(invalid_image());
    }
    let mut chunks = &bytes[12..];
    let mut frame = None;
    let mut canvas = None;
    while !chunks.is_empty() {
        let Some((header, data)) = chunks.split_first_chunk::<8>() else {
            return Err(invalid_image());
        };
        let size = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        // Check the declared size before accounting for RIFF's even-byte padding.
        let payload = data.get(..size).ok_or_else(invalid_image)?;
        match &header[..4] {
            b"ANIM" | b"ANMF" => return Err(animated_webp()),
            b"VP8X" if payload.first().is_some_and(|flags| flags & 0x02 != 0) => {
                return Err(animated_webp());
            }
            b"VP8X" => {
                let Ok([_, _, _, _, w0, w1, w2, h0, h1, h2]) = <[u8; 10]>::try_from(payload) else {
                    return Err(invalid_image());
                };
                let width = 1 + u32::from_le_bytes([w0, w1, w2, 0]);
                let height = 1 + u32::from_le_bytes([h0, h1, h2, 0]);
                check_dimensions(width, height)?;
                if canvas.replace((width, height)).is_some() {
                    return Err(invalid_image());
                }
            }
            b"VP8 " | b"VP8L" => {
                if frame.is_some() {
                    return Err(animated_webp());
                }
                // The lossy decoder can allocate from the frame header before checking the canvas.
                let (width, height) = match (&header[..4], payload) {
                    (b"VP8 ", [_, _, _, 0x9d, 0x01, 0x2a, w0, w1, h0, h1, ..]) => (
                        u32::from(u16::from_le_bytes([*w0, *w1]) & 0x3fff),
                        u32::from(u16::from_le_bytes([*h0, *h1]) & 0x3fff),
                    ),
                    (b"VP8L", [0x2f, b0, b1, b2, b3, ..]) => {
                        let dims = u32::from_le_bytes([*b0, *b1, *b2, *b3]);
                        (1 + (dims & 0x3fff), 1 + ((dims >> 14) & 0x3fff))
                    }
                    _ => return Err(invalid_image()),
                };
                check_dimensions(width, height)?;
                frame = Some((width, height));
            }
            _ => {}
        }
        chunks = data.get(size + (size % 2)..).ok_or_else(invalid_image)?;
    }
    if frame.is_none() || canvas.is_some_and(|canvas| Some(canvas) != frame) {
        return Err(invalid_image());
    }
    Ok(())
}

fn encode_pixels(
    pixels: DynamicImage,
    input_format: ImageFormat,
) -> Result<(&'static str, Vec<u8>), EngineError> {
    let width = pixels.width();
    let height = pixels.height();
    let alpha = pixels.color().has_alpha();
    let mut encoded = Vec::new();
    if alpha || input_format == ImageFormat::Png {
        PngEncoder::new(&mut encoded)
            .write_image(pixels.as_bytes(), width, height, pixels.color().into())
            .map_err(encode_error)?;
        if encoded.len() <= MAX_ENCODED_IMAGE_BYTES {
            return Ok((PNG_MIME, encoded));
        }
    }
    let rgb = if alpha {
        let rgba = pixels.into_rgba8();
        image::RgbImage::from_fn(width, height, |x, y| {
            let [red, green, blue, alpha] = rgba.get_pixel(x, y).0;
            let alpha = u16::from(alpha);
            image::Rgb([red, green, blue].map(|channel| {
                ((u16::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
            }))
        })
    } else {
        pixels.into_rgb8()
    };
    for quality in [90, 80, 70] {
        encoded.clear();
        JpegEncoder::new_with_quality(&mut encoded, quality)
            .encode_image(&rgb)
            .map_err(encode_error)?;
        if encoded.len() <= MAX_ENCODED_IMAGE_BYTES {
            return Ok((JPEG_MIME, encoded));
        }
    }
    Err(image_too_large())
}

fn decode_error(error: ImageError) -> EngineError {
    if matches!(error, ImageError::Limits(_)) {
        image_too_large()
    } else {
        invalid_image()
    }
}

fn encode_error(_: ImageError) -> EngineError {
    EngineError::new("image_encode_failed", "Image could not be normalized.")
}

fn invalid_image() -> EngineError {
    EngineError::new("invalid_image", "Image is malformed or cannot be decoded.")
}

fn image_too_large() -> EngineError {
    EngineError::new(
        "image_too_large",
        "Image exceeds the supported size limits.",
    )
}

fn animated_webp() -> EngineError {
    EngineError::new(
        "animated_image_unsupported",
        "Animated and multiframe WebP images are unsupported.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use image::codecs::webp::WebPEncoder;
    use image::{ExtendedColorType, GrayImage, Luma, Rgba, RgbaImage};

    #[test]
    fn normalizes_png_and_preserves_alpha_without_metadata() {
        let pixel = [12, 34, 56, 78];
        let mut input = Vec::new();
        let mut encoder = PngEncoder::new(&mut input);
        encoder
            .set_exif_metadata(b"fixture-metadata".to_vec())
            .unwrap();
        encoder
            .write_image(&pixel, 1, 1, ExtendedColorType::Rgba8)
            .unwrap();

        let normalized = normalize_image(&input).unwrap();
        assert_eq!(normalized.mime_type, PNG_MIME);
        assert_eq!((normalized.width, normalized.height), (1, 1));
        assert_eq!(normalized.sha256, image_digest(&normalized.encoded));
        assert!(normalized
            .to_data_url()
            .starts_with("data:image/png;base64,"));
        let mut decoder = image_reader(
            &normalized.encoded,
            ImageFormat::Png,
            MAX_NORMALIZED_LONG_SIDE,
        )
        .into_decoder()
        .unwrap();
        assert!(decoder.exif_metadata().unwrap().is_none());
        let decoded = DynamicImage::from_decoder(decoder).unwrap().into_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, pixel);
    }

    #[test]
    fn applies_all_jpeg_exif_orientations_and_strips_app1() {
        let input =
            GrayImage::from_fn(24, 16, |x, y| Luma([20 + 40 * (x / 8 + 3 * (y / 8)) as u8]));
        let expected = [
            ((24, 16), [0, 1, 2, 3, 4, 5]),
            ((24, 16), [2, 1, 0, 5, 4, 3]),
            ((24, 16), [5, 4, 3, 2, 1, 0]),
            ((24, 16), [3, 4, 5, 0, 1, 2]),
            ((16, 24), [0, 3, 1, 4, 2, 5]),
            ((16, 24), [3, 0, 4, 1, 5, 2]),
            ((16, 24), [5, 2, 4, 1, 3, 0]),
            ((16, 24), [2, 5, 1, 4, 0, 3]),
            ((24, 16), [0, 1, 2, 3, 4, 5]),
        ];
        for (index, (dimensions, expected_blocks)) in expected.into_iter().enumerate() {
            let orientation = index as u8 + 1;
            let exif = if orientation == 9 {
                vec![b'I', b'I', 42, 0, 255, 255, 255, 255]
            } else if orientation.is_multiple_of(2) {
                vec![
                    b'M',
                    b'M',
                    0,
                    42,
                    0,
                    0,
                    0,
                    8,
                    0,
                    1,
                    1,
                    18,
                    0,
                    3,
                    0,
                    0,
                    0,
                    1,
                    0,
                    orientation,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ]
            } else {
                vec![
                    b'I',
                    b'I',
                    42,
                    0,
                    8,
                    0,
                    0,
                    0,
                    1,
                    0,
                    18,
                    1,
                    3,
                    0,
                    1,
                    0,
                    0,
                    0,
                    orientation,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ]
            };
            let mut jpeg = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 100);
            encoder.set_exif_metadata(exif).unwrap();
            encoder.encode_image(&input).unwrap();

            let normalized = normalize_image(&jpeg).unwrap();
            assert_eq!(normalized.mime_type, JPEG_MIME);
            assert_eq!((normalized.width, normalized.height), dimensions);
            let mut decoder = image_reader(
                &normalized.encoded,
                ImageFormat::Jpeg,
                MAX_NORMALIZED_LONG_SIDE,
            )
            .into_decoder()
            .unwrap();
            assert!(decoder.exif_metadata().unwrap().is_none());
            let decoded = DynamicImage::from_decoder(decoder).unwrap().into_luma8();
            let columns = dimensions.0 / 8;
            for (block, expected) in expected_blocks.into_iter().enumerate() {
                let block = block as u32;
                let value = decoded
                    .get_pixel(4 + 8 * (block % columns), 4 + 8 * (block / columns))
                    .0[0];
                assert!(
                    value.abs_diff(20 + 40 * expected) <= 3,
                    "orientation {orientation}, block {block}"
                );
            }
        }
    }

    #[test]
    fn downscales_without_distorting_aspect_ratio() {
        let pixels = GrayImage::new(4096, 8);
        let mut input = Vec::new();
        PngEncoder::new(&mut input)
            .write_image(pixels.as_raw(), 4096, 8, ExtendedColorType::L8)
            .unwrap();
        let normalized = normalize_image(&input).unwrap();
        assert_eq!((normalized.width, normalized.height), (2048, 4));
    }

    #[test]
    fn validates_input_limits_and_allowed_formats() {
        assert_eq!(
            normalize_image(&vec![0; MAX_INPUT_IMAGE_BYTES + 1])
                .unwrap_err()
                .code,
            "image_too_large"
        );
        for (width, height) in [(8193u32, 1u32), (4001, 4000)] {
            let mut png = PNG_MAGIC.to_vec();
            png.extend_from_slice(b"\0\0\0\x0dIHDR");
            png.extend_from_slice(&width.to_be_bytes());
            png.extend_from_slice(&height.to_be_bytes());
            assert_eq!(normalize_image(&png).unwrap_err().code, "image_too_large");
        }
        assert_eq!(
            normalize_image(b"GIF89a").unwrap_err().code,
            "unsupported_image_format"
        );
        assert_eq!(
            normalize_image(PNG_MAGIC).unwrap_err().code,
            "invalid_image"
        );
    }

    fn append_webp_chunk(webp: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
        webp.extend_from_slice(fourcc);
        webp.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        webp.extend_from_slice(payload);
        if !payload.len().is_multiple_of(2) {
            webp.push(0);
        }
        let riff_size = (webp.len() - 8) as u32;
        webp[4..8].copy_from_slice(&riff_size.to_le_bytes());
    }

    #[test]
    fn accepts_static_webp_and_rejects_animation_indicators() {
        let mut webp = Vec::new();
        WebPEncoder::new_lossless(&mut webp)
            .write_image(&[255, 0, 255, 0], 1, 1, ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(normalize_image(&webp).unwrap().mime_type, PNG_MIME);

        for (chunk, payload) in [
            (b"VP8X", &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0][..]),
            (b"ANIM", &[0; 6][..]),
            (b"ANMF", &[0; 24][..]),
            (b"VP8L", &[0x2f, 0, 0, 0, 0][..]),
        ] {
            let mut modified = webp.clone();
            append_webp_chunk(&mut modified, chunk, payload);
            assert_eq!(
                normalize_image(&modified).unwrap_err().code,
                "animated_image_unsupported"
            );
        }
        let mut oversized_frame = b"RIFF\0\0\0\0WEBP".to_vec();
        append_webp_chunk(&mut oversized_frame, b"VP8X", &[0; 10]);
        append_webp_chunk(&mut oversized_frame, b"VP8L", &[0x2f, 0, 32, 0, 0]);
        assert_eq!(
            normalize_image(&oversized_frame).unwrap_err().code,
            "image_too_large"
        );
    }

    #[test]
    fn falls_back_to_baseline_jpeg_with_alpha_flattened_on_white() {
        let mut state = 1u32;
        let rgba = RgbaImage::from_fn(2048, 832, |x, y| {
            if x < 16 && y < 16 {
                return Rgba([0; 4]);
            }
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            Rgba(state.to_le_bytes())
        });
        let (mime, encoded) =
            encode_pixels(DynamicImage::ImageRgba8(rgba), ImageFormat::Png).unwrap();
        assert_eq!(mime, JPEG_MIME);
        assert!(encoded.len() <= MAX_ENCODED_IMAGE_BYTES);
        assert!(encoded.windows(2).any(|bytes| bytes == [0xff, 0xc0]));
        let decoded = image::load_from_memory_with_format(&encoded, ImageFormat::Jpeg)
            .unwrap()
            .into_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255; 3]);
    }

    #[test]
    fn redacts_payloads_and_preserves_legacy_message_json() {
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&[0], 1, 1, ExtendedColorType::L8)
            .unwrap();
        let normalized = normalize_image(&png).unwrap();
        let debug = format!("{normalized:?}");
        assert!(debug.contains(&format!("[redacted {} bytes]", normalized.encoded.len())));
        assert!(!debug.contains(&normalized.to_base64()));
        let mut part = normalized.into_image_part();
        part.validate_payload().unwrap();
        assert!(
            format!("{part:?}").contains(&format!("[redacted {} bytes]", part.base64_data.len()))
        );
        assert!(!format!("{part:?}").contains(&part.base64_data));
        part.width += 1;
        assert_eq!(part.validate_payload().unwrap_err().code, "invalid_image");
        part.width -= 1;
        part.sha256.replace_range(..1, "z");
        assert_eq!(part.validate_payload().unwrap_err().code, "invalid_image");

        let old_json = r#"{"role":"user","content":"hello"}"#;
        let message: Message = serde_json::from_str(old_json).unwrap();
        assert_eq!(serde_json::to_string(&message).unwrap(), old_json);
        let json = serde_json::to_string(&part).unwrap();
        assert!(!json.contains("base64_data"));
        assert!(!json.contains(&part.base64_data));
        let mut parts = vec![part.clone(); MAX_IMAGES_PER_RUN];
        validate_images_per_turn(&parts).unwrap();
        parts.push(part);
        assert_eq!(
            validate_images_per_turn(&parts).unwrap_err().code,
            "too_many_images"
        );
    }
}
