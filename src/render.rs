use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::error::{ImageError, LimitError, LimitErrorKind};
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, Rgb, RgbImage};

use crate::{Error, Fit, Region, Spec};

/// 読み込む画像の上限 (メモリを使い切らないため)。
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// 幅・高さの上限 (px)
    pub max_dimension: u32,
    /// 展開した後の画素の大きさ (幅 x 高さ x 1 画素のバイト数) の上限 (バイト)。
    ///
    /// 処理全体の最大メモリではない (展開の途中や、回転・縮小の作業領域は含まない)。
    /// PNG では付属の情報の読み込みにも効くので、画素が上限以内でも断ることがある。
    pub max_alloc: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_dimension: 12_000,
            max_alloc: 512 * 1024 * 1024,
        }
    }
}

/// 上限を超えた元画像のエラー (`image` crate が寸法で断るときと同じ種類)。
pub(crate) fn too_large() -> Error {
    ImageError::Limits(LimitError::from_kind(LimitErrorKind::InsufficientMemory)).into()
}

/// 元画像のバイト列からサムネイル (JPEG) を作る。
///
/// EXIF の回転を補正してから、`region` があれば切り抜き、`spec` の枠に合わせて縮小する。
/// 元の画像より大きくはしない。透過は白の上に重ねる。
pub fn render(
    source: &[u8],
    spec: &Spec,
    region: Option<&Region>,
    limits: &Limits,
) -> Result<Vec<u8>, Error> {
    let mut reader = ImageReader::new(Cursor::new(source))
        .with_guessed_format()
        .map_err(ImageError::IoError)?;
    let mut image_limits = image::Limits::default();
    image_limits.max_image_width = Some(limits.max_dimension);
    image_limits.max_image_height = Some(limits.max_dimension);
    image_limits.max_alloc = Some(limits.max_alloc);
    reader.limits(image_limits);

    let mut decoder = reader.into_decoder()?;
    // `from_decoder` は `max_alloc` を見ずに画素の領域を確保するので、その前に比べる
    if decoder.total_bytes() > limits.max_alloc {
        return Err(too_large());
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);

    if let Some(region) = region {
        image = crop_region(&image, region)?;
    }
    encode(fit(image, spec), spec)
}

pub(crate) fn encode(image: DynamicImage, spec: &Spec) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut out, spec.quality.clamp(1, 100));
    flatten(image).write_with_encoder(encoder)?;
    Ok(out)
}

/// 枠の左・上・右・下を、画像の幅・高さに対する比率で返す。
///
/// 枠が画像からはみ出した分は切り詰める (画像の端に掛かる枠をそのまま渡せるようにする)。
/// 残りの大きさが 0 かどうかは、呼ぶ側が見る。
pub(crate) fn region_edges(region: &Region) -> Result<[f64; 4], Error> {
    let valid = [region.left, region.top, region.width, region.height]
        .iter()
        .all(|v| v.is_finite());
    if !valid || region.width <= 0.0 || region.height <= 0.0 {
        return Err(Error::InvalidRegion);
    }
    Ok([
        region.left.max(0.0),
        region.top.max(0.0),
        (region.left + region.width).min(1.0),
        (region.top + region.height).min(1.0),
    ])
}

fn crop_region(image: &DynamicImage, region: &Region) -> Result<DynamicImage, Error> {
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    let [left, top, right, bottom] = region_edges(region)?;
    let (left, top) = ((left * w).floor(), (top * h).floor());
    let (right, bottom) = ((right * w).ceil(), (bottom * h).ceil());
    if right <= left || bottom <= top {
        return Err(Error::InvalidRegion);
    }
    Ok(image.crop_imm(
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom - top) as u32,
    ))
}

fn fit(image: DynamicImage, spec: &Spec) -> DynamicImage {
    let (width, height) = (spec.width.max(1), spec.height.max(1));
    match spec.fit {
        Fit::Inside => {
            if image.width() <= width && image.height() <= height {
                image
            } else {
                image.resize(width, height, FilterType::Lanczos3)
            }
        }
        Fit::Cover => {
            if image.width() >= width && image.height() >= height {
                image.resize_to_fill(width, height, FilterType::Lanczos3)
            } else {
                // 元のほうが小さい: 拡大せず、枠の縦横比で中央を切り抜くだけにする
                let scale = f64::min(
                    f64::from(image.width()) / f64::from(width),
                    f64::from(image.height()) / f64::from(height),
                );
                let w = ((f64::from(width) * scale).floor() as u32).clamp(1, image.width());
                let h = ((f64::from(height) * scale).floor() as u32).clamp(1, image.height());
                image.crop_imm((image.width() - w) / 2, (image.height() - h) / 2, w, h)
            }
        }
    }
}

/// JPEG は透過を持てないので、白の上に重ねて RGB にする。
fn flatten(image: DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return DynamicImage::ImageRgb8(image.into_rgb8());
    }
    let rgba = image.into_rgba8();
    let mut rgb = RgbImage::new(rgba.width(), rgba.height());
    for (to, from) in rgb.pixels_mut().zip(rgba.pixels()) {
        let alpha = u32::from(from[3]);
        let blend = |c: u8| ((u32::from(c) * alpha + 255 * (255 - alpha)) / 255) as u8;
        *to = Rgb([blend(from[0]), blend(from[1]), blend(from[2])]);
    }
    DynamicImage::ImageRgb8(rgb)
}
