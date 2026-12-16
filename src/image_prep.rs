//! Validates and shrinks question images before they are stored and packed into exams.

use image::{
    codecs::jpeg::JpegEncoder, imageops::FilterType, metadata::Orientation, DynamicImage,
    ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, RgbImage,
};
use std::io::Cursor;

pub const MAX_UPLOAD: usize = 5 * 1024 * 1024;
/// Images at or under this size and `MAX_SIDE` are stored as uploaded.
const KEEP_BYTES: usize = 307_200;
const MAX_SIDE: u32 = 1280;
const JPEG_QUALITY: u8 = 80;
/// Decoded-size cap: a 48 MP RGB phone photo (144 MB) fits, a crafted 16-bit RGBA image does not.
const MAX_ALLOC: u64 = 256 * 1024 * 1024;

const BAD_TYPE: &str = "Gambar harus JPEG atau PNG";
const CORRUPT: &str = "Gambar rusak atau tidak bisa dibaca";
const TOO_LARGE_RES: &str = "Gambar terlalu besar resolusinya";

/// Returns the mime type when `b` starts with JPEG or PNG magic bytes.
pub fn sniff_image(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else {
        None
    }
}

fn decode_err(e: ImageError) -> &'static str {
    match e {
        ImageError::Limits(_) => TOO_LARGE_RES,
        _ => CORRUPT,
    }
}

/// Decodes (bounded against decompression bombs), applies EXIF rotation because the Android
/// app ignores it, and shrinks to `MAX_SIDE`. Returns the bytes to store and their mime type.
pub fn prepare(bytes: &[u8]) -> Result<(Vec<u8>, &'static str), &'static str> {
    let mime = sniff_image(bytes).ok_or(BAD_TYPE)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8000);
    limits.max_image_height = Some(8000);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| CORRUPT)?;
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(decode_err)?;
    // into_decoder only checks dimensions; the allocation cap must be checked here.
    if decoder.total_bytes() > MAX_ALLOC {
        return Err(TOO_LARGE_RES);
    }
    let exif = decoder.exif_metadata().unwrap_or(None);
    let orientation = exif
        .as_deref()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(decode_err)?;
    let fits = img.width().max(img.height()) <= MAX_SIDE;
    // Exif may carry GPS and camera data: only metadata-free images are kept as uploaded.
    if fits && bytes.len() <= KEEP_BYTES && exif.is_none() {
        return Ok((bytes.to_vec(), mime));
    }
    if !fits {
        img = img.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle);
    }
    // After the resize, so the rotation copies the small image (1280 box is symmetric).
    img.apply_orientation(orientation);
    if mime == "image/png" {
        let mut out = Cursor::new(vec![]);
        img.write_to(&mut out, ImageFormat::Png)
            .map_err(|_| CORRUPT)?;
        if out.get_ref().len() <= KEEP_BYTES {
            return Ok((out.into_inner(), mime));
        }
    }
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&on_white(&img))
        .map_err(|_| CORRUPT)?;
    Ok((out, "image/jpeg"))
}

/// JPEG has no alpha: blend transparent pixels onto white instead of the default black.
fn on_white(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let blend = |c: u8| ((c as u16 * a as u16 + 255 * (255 - a as u16)) / 255) as u8;
        image::Rgb([blend(r), blend(g), blend(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        codecs::jpeg::JpegEncoder, DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage,
    };
    use std::io::Cursor;

    // Deterministic pseudo-noise so tests need no RNG dependency.
    fn noise(seed: &mut u32) -> u8 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 24) as u8
    }

    fn jpeg(img: &RgbImage, q: u8) -> Vec<u8> {
        let mut out = vec![];
        JpegEncoder::new_with_quality(&mut out, q)
            .encode_image(img)
            .unwrap();
        out
    }

    fn png(img: &DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(vec![]);
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn photo(w: u32, h: u32) -> RgbImage {
        let mut s = 7;
        RgbImage::from_fn(w, h, |x, y| {
            let n = noise(&mut s) / 16;
            Rgb([
                ((x * 255 / w) as u8).saturating_add(n),
                ((y * 255 / h) as u8).saturating_add(n),
                128,
            ])
        })
    }

    fn dims(b: &[u8]) -> (u32, u32) {
        let i = image::load_from_memory(b).unwrap();
        (i.width(), i.height())
    }

    #[test]
    fn small_image_kept_byte_for_byte() {
        let input = jpeg(&photo(200, 100), 85);
        let (out, mime) = prepare(&input).unwrap();
        assert_eq!(out, input);
        assert_eq!(mime, "image/jpeg");
    }

    #[test]
    fn large_jpeg_resized_to_1280() {
        let input = jpeg(&photo(4000, 3000), 95);
        assert!(
            input.len() > 1024 * 1024,
            "fixture too small: {}",
            input.len()
        );
        let (out, mime) = prepare(&input).unwrap();
        assert_eq!(mime, "image/jpeg");
        let (w, h) = dims(&out);
        assert_eq!(w, 1280);
        assert!((h as i32 - 960).abs() <= 1, "height {h}");
        assert!(out.len() <= 400 * 1024, "output {} bytes", out.len());
    }

    #[test]
    fn large_png_stays_png_when_small_enough() {
        let input = png(&DynamicImage::ImageRgb8(RgbImage::from_pixel(
            3000,
            2000,
            Rgb([30, 90, 200]),
        )));
        let (out, mime) = prepare(&input).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(dims(&out), (1280, 853));
    }

    #[test]
    fn transparent_png_flattened_on_white() {
        let mut s = 3;
        let img = RgbaImage::from_fn(3000, 3000, |_, _| {
            Rgba([noise(&mut s), noise(&mut s), noise(&mut s), 0])
        });
        let input = png(&DynamicImage::ImageRgba8(img));
        let (out, mime) = prepare(&input).unwrap();
        assert_eq!(mime, "image/jpeg");
        let px = image::load_from_memory(&out).unwrap().to_rgb8();
        let c = px.get_pixel(640, 640);
        assert!(c.0.iter().all(|&v| v >= 250), "centre pixel {c:?}");
    }

    #[test]
    fn exif_orientation_applied() {
        let base = jpeg(&photo(40, 20), 90);
        // APP1 Exif, little-endian TIFF, one IFD entry: Orientation (0x0112) = 6 (rotate 90 CW).
        let app1: [u8; 36] = [
            0xFF, 0xE1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 0x2A, 0, 8, 0, 0, 0,
            1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut input = base[..2].to_vec();
        input.extend_from_slice(&app1);
        input.extend_from_slice(&base[2..]);
        let (out, _) = prepare(&input).unwrap();
        assert_eq!(dims(&out), (20, 40));
    }

    #[test]
    fn corrupt_image_rejected() {
        let mut input = vec![0xFF, 0xD8, 0xFF, 0xE0];
        input.extend_from_slice(b"this is not really a jpeg");
        assert_eq!(prepare(&input), Err("Gambar rusak atau tidak bisa dibaca"));
    }

    #[test]
    fn over_8000px_rejected() {
        let input = png(&DynamicImage::ImageRgb8(RgbImage::new(9000, 10)));
        assert_eq!(prepare(&input), Err("Gambar terlalu besar resolusinya"));
    }

    #[test]
    fn wrong_magic_rejected() {
        assert_eq!(
            prepare(b"MZ\x90\x00 exe"),
            Err("Gambar harus JPEG atau PNG")
        );
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    #[test]
    fn huge_decode_size_rejected_before_allocation() {
        // A 1x1 RGBA16 PNG whose header is patched to claim 6000x6000 (288 MB decoded),
        // under the 8000 px cap but over the allocation cap.
        let one =
            DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(1, 1, Rgba([1u16, 2, 3, 4])));
        let mut input = png(&one);
        input[16..20].copy_from_slice(&6000u32.to_be_bytes());
        input[20..24].copy_from_slice(&6000u32.to_be_bytes());
        let crc = crc32(&input[12..29]);
        input[29..33].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(prepare(&input), Err("Gambar terlalu besar resolusinya"));
    }

    #[test]
    fn small_image_with_exif_is_reencoded_without_metadata() {
        let base = jpeg(&photo(40, 20), 90);
        // Orientation 1 (upright) but an Exif block is present: it may carry GPS and must not
        // reach the students' exam package.
        let app1: [u8; 36] = [
            0xFF, 0xE1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 0x2A, 0, 8, 0, 0, 0,
            1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut input = base[..2].to_vec();
        input.extend_from_slice(&app1);
        input.extend_from_slice(&base[2..]);
        let (out, mime) = prepare(&input).unwrap();
        assert_eq!(mime, "image/jpeg");
        assert!(!out.windows(4).any(|w| w == b"Exif"), "Exif kept");
        assert_eq!(dims(&out), (40, 20));
    }
}
