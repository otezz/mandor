//! Makes pictures and files ready to go along with a message, and links to be dragged.

use std::io::Cursor;
use std::path::Path;

use anyhow::Result;
use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader};
use rune::{DragImage, Pixels};

use crate::components::LINK_CHIP;
use crate::conversation::Attachment;

/// The API takes up to 5 MB of base64, and scales down anything over about 1568 px itself.
const MOST_EDGE: u32 = 2000;
const MOST_BYTES: usize = 3_700_000;
const THUMB_EDGE: u32 = 240;

fn media_type(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

pub fn is_picture(path: &Path) -> bool {
    ImageFormat::from_path(path).is_ok_and(|f| media_type(f).is_some())
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn jpeg(picture: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    picture
        .to_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))?;
    Ok(out)
}

fn png(picture: &DynamicImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// A picture as claude takes it, upright and with nothing else in the file, made smaller only when
/// it is too big, with a small preview.
/// Slow for large ones.
pub fn prepare(bytes: &[u8]) -> Result<Attachment> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader.format();
    let mut decoder = reader.into_decoder()?;
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Such as where a photo was taken. What can't be read may tell it too.
    let more = [
        decoder.exif_metadata(),
        decoder.xmp_metadata(),
        decoder.iptc_metadata(),
    ];
    let tells_more = more.iter().any(|found| !matches!(found, Ok(None)));
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(turned);
    let thumb = jpeg(&picture.thumbnail(THUMB_EDGE, THUMB_EDGE), 75)?;
    let fits = bytes.len() <= MOST_BYTES
        && picture.width().max(picture.height()) <= MOST_EDGE
        && !tells_more;
    let (kind, data) = match format.and_then(media_type) {
        Some(kind) if fits => (kind, base64(bytes)),
        _ => {
            let smaller = if picture.width().max(picture.height()) > MOST_EDGE {
                picture.resize(MOST_EDGE, MOST_EDGE, image::imageops::FilterType::Triangle)
            } else {
                picture
            };
            let sharp = match format {
                // Already lossy, and many times larger without that.
                Some(ImageFormat::Jpeg) => None,
                _ => Some(png(&smaller)?).filter(|png| png.len() <= MOST_BYTES),
            };
            match sharp {
                Some(png) => ("image/png", base64(&png)),
                None => ("image/jpeg", base64(&jpeg(&smaller, 85)?)),
            }
        }
    };
    let mut attachment = Attachment::new(kind, &data);
    attachment.thumb = format!("data:image/jpeg;base64,{}", base64(&thumb)).into();
    Ok(attachment)
}

/// Paths as they go into a message.
pub fn quote_paths(paths: &[String]) -> String {
    let quote = |p: &String| match p.contains(char::is_whitespace) {
        true => format!("\"{p}\""),
        false => p.clone(),
    };
    paths.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// What the pixels of a `link_chip` are as the picture of a drag, in a window at `zoom`.
pub fn dragged_chip(chip: &Pixels, zoom: f32) -> Option<DragImage> {
    let (w, h, pixels) = chip.to_rgba()?;
    let image = DragImage::rgba(w, h, &pixels)?;
    let (w, h) = LINK_CHIP;
    Some(image.size(w * zoom, h * zoom).hotspot(0.0, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(a: &Attachment) -> (u32, u32) {
        let bytes = base64::engine::general_purpose::STANDARD.decode(&*a.data);
        let picture = image::load_from_memory(&bytes.unwrap()).unwrap();
        (picture.width(), picture.height())
    }

    #[test]
    fn a_small_picture_goes_as_it_is() {
        let bytes = png(&DynamicImage::new_rgba8(30, 20)).unwrap();
        let a = prepare(&bytes).unwrap();
        assert_eq!(a.media_type, "image/png");
        assert_eq!(&*a.data, base64(&bytes));
        assert!(a.thumb.starts_with("data:image/jpeg;base64,"));
    }

    #[test]
    fn a_large_picture_is_made_smaller() {
        let bytes = png(&DynamicImage::new_rgb8(4000, 1000)).unwrap();
        assert_eq!(size(&prepare(&bytes).unwrap()), (2000, 500));
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        assert!(prepare(b"not a picture").is_err());
        assert!(is_picture(Path::new("a/B.PNG")) && is_picture(Path::new("a.jpeg")));
        assert!(!is_picture(Path::new("a.rs")) && !is_picture(Path::new("png")));
    }

    #[test]
    fn paths_with_spaces_are_quoted() {
        let paths = ["/a/b".to_owned(), "/a/b c".to_owned()];
        assert_eq!(quote_paths(&paths), "/a/b \"/a/b c\"");
    }

    /// A JPEG with a red, a green, a blue and a white quarter, and how to turn it.
    fn photo(orientation: u8) -> Vec<u8> {
        let quarters = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];
        let picture = image::RgbImage::from_fn(64, 32, |x, y| {
            image::Rgb(quarters[(x / 32 + y / 16 * 2) as usize])
        });
        let plain = jpeg(&picture.into(), 95).unwrap();
        let mut exif = *b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x01\0\0\0\0\0\0\0";
        exif[28] = orientation;
        [&plain[..2], &exif, &plain[2..]].concat()
    }

    fn sent(a: &Attachment) -> Vec<u8> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(&*a.data);
        bytes.unwrap()
    }

    #[test]
    fn photos_are_sent_upright_and_without_what_else_is_in_the_file() {
        let shown = [
            "RGBW", "GRWB", "WBGR", "BWRG", "RBGW", "BRWG", "WGBR", "GWRB",
        ];
        for (orientation, shown) in (1..).zip(shown) {
            let photo = photo(orientation);
            assert!(photo.windows(4).any(|w| w == b"Exif"));
            let bytes = sent(&prepare(&photo).unwrap());
            assert!(!bytes.windows(4).any(|w| w == b"Exif"), "{orientation}");
            let picture = image::load_from_memory(&bytes).unwrap().to_rgb8();
            let (w, h) = picture.dimensions();
            assert_eq!((w, h), if orientation < 5 { (64, 32) } else { (32, 64) });
            let name = |x, y| match picture.get_pixel(x, y).0.map(|c| c > 127) {
                [true, false, false] => 'R',
                [false, true, false] => 'G',
                [false, false, true] => 'B',
                _ => 'W',
            };
            let (left, right, top, bottom) = (w / 4, w * 3 / 4, h / 4, h * 3 / 4);
            let quarters = [(left, top), (right, top), (left, bottom), (right, bottom)];
            let quarters: String = quarters.map(|(x, y)| name(x, y)).iter().collect();
            assert_eq!(quarters, shown, "{orientation}");
        }
    }

    #[test]
    fn damaged_extras_go_and_the_photo_stays() {
        let mut photo = photo(6);
        // Its list of extras now begins far past the end.
        photo[16..20].fill(0xff);
        let bytes = sent(&prepare(&photo).unwrap());
        assert!(!bytes.windows(4).any(|w| w == b"Exif"));
        let picture = image::load_from_memory(&bytes).unwrap();
        assert_eq!((picture.width(), picture.height()), (64, 32));
    }

    #[test]
    fn a_picture_with_transparency_keeps_it() {
        let clear = image::RgbaImage::from_pixel(MOST_EDGE + 100, 8, image::Rgba([9, 9, 9, 0]));
        let sent = prepare(&png(&clear.into()).unwrap()).unwrap();
        assert_eq!(&*sent.media_type, "image/png");
        let bytes = self::sent(&sent);
        let picture = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(picture.get_pixel(0, 0).0[3], 0);
    }
}
