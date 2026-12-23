//! Makes pictures and files ready to go along with a message.

use std::io::Cursor;
use std::path::Path;

use anyhow::Result;
use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, ImageReader};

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

/// A picture as claude takes it, made smaller only when it is too big, with a small preview.
/// Slow for large ones.
pub fn prepare(bytes: &[u8]) -> Result<Attachment> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let known = reader.format().and_then(media_type);
    let picture = reader.decode()?;
    let thumb = jpeg(&picture.thumbnail(THUMB_EDGE, THUMB_EDGE), 75)?;
    let fits = bytes.len() <= MOST_BYTES && picture.width().max(picture.height()) <= MOST_EDGE;
    let (kind, data) = match known {
        Some(kind) if fits => (kind, base64(bytes)),
        _ => {
            let smaller = if picture.width().max(picture.height()) > MOST_EDGE {
                picture.resize(MOST_EDGE, MOST_EDGE, image::imageops::FilterType::Triangle)
            } else {
                picture
            };
            let sharp = png(&smaller)?;
            if sharp.len() <= MOST_BYTES {
                ("image/png", base64(&sharp))
            } else {
                ("image/jpeg", base64(&jpeg(&smaller, 85)?))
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
}
