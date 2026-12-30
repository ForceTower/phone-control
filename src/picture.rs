use image::{DynamicImage, codecs::jpeg::JpegEncoder, imageops::FilterType};

use crate::error::{Error, Result};

const QUALITY: u8 = 85;

pub fn scaled_jpeg(png: &[u8], scale: f64) -> Result<Vec<u8>> {
    let unreadable = |error| Error::Phone(format!("The screenshot could not be read: {error}"));
    let picture = image::load_from_memory(png).map_err(unreadable)?;
    // At one pixel per point, positions in the picture are the coordinates tap_point expects.
    let side = |pixels: u32| (f64::from(pixels) / scale).round() as u32;
    let small = picture.resize_exact(side(picture.width()), side(picture.height()), FilterType::Lanczos3);
    let mut jpeg = Vec::new();
    DynamicImage::from(small.into_rgb8())
        .write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, QUALITY))
        .map_err(unreadable)?;
    Ok(jpeg)
}
