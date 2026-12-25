use std::collections::HashSet;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::{InterpreterSettings, InterpreterWarning, TransformExt};
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, Stream};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{render_into, RenderCache, RenderSettings};
use image::error::{DecodingError, ImageError, ImageFormatHint};
use image::{DynamicImage, RgbImage};

use crate::render::{encode, region_edges, too_large};
use crate::{Error, Fit, Limits, Region, Spec};

/// 描く前の検査でたどる XObject の数の上限。
const MAX_X_OBJECTS: usize = 10_000;

/// フォントが埋め込まれていない日本語などの PDF に使う、代わりのフォント。
///
/// ファイルは、初めて要るときに読み、使い回す。片方だけを設定すると、どちらの書体にもそれを使う。
/// 設定しないと、そうした PDF はエラーになる (文字の欠けたサムネイルを保存しないため)。
#[derive(Debug, Clone, Default)]
pub struct PdfFonts {
    sans: Option<Arc<FontFile>>,
    serif: Option<Arc<FontFile>>,
}

impl PdfFonts {
    /// ゴシック体。`index` は `.ttc` の中の番号 (`.ttf` / `.otf` は 0)。
    pub fn sans(mut self, path: impl Into<PathBuf>, index: u32) -> Self {
        self.sans = Some(Arc::new(FontFile::new(path.into(), index)));
        self
    }

    /// 明朝体。`index` は `.ttc` の中の番号 (`.ttf` / `.otf` は 0)。
    pub fn serif(mut self, path: impl Into<PathBuf>, index: u32) -> Self {
        self.serif = Some(Arc::new(FontFile::new(path.into(), index)));
        self
    }

    fn load(&self, serif: bool) -> Result<(FontData, u32), String> {
        let (first, second) = if serif {
            (&self.serif, &self.sans)
        } else {
            (&self.sans, &self.serif)
        };
        first
            .as_ref()
            .or(second.as_ref())
            .ok_or(
                "フォントが埋め込まれていない文字があり、代わりのフォント (PdfFonts) が要ります",
            )?
            .load()
    }
}

struct FontFile {
    path: PathBuf,
    index: u32,
    data: OnceLock<FontData>,
}

impl FontFile {
    fn new(path: PathBuf, index: u32) -> Self {
        Self {
            path,
            index,
            data: OnceLock::new(),
        }
    }

    fn load(&self) -> Result<(FontData, u32), String> {
        if let Some(data) = self.data.get() {
            return Ok((data.clone(), self.index));
        }
        let path = self.path.display();
        let bytes = std::fs::read(&self.path)
            .map_err(|e| format!("代わりのフォント {path} を読めません: {e}"))?;
        // 使えないフォントを渡すと、文字の無い画像が成功として返るので、先に見る
        if self.index >= font_count(&bytes) {
            return Err(format!(
                "代わりのフォント {path} の {} 番は、使えるフォントではありません",
                self.index
            ));
        }
        let data = self.data.get_or_init(|| Arc::new(bytes));
        Ok((data.clone(), self.index))
    }
}

impl fmt::Debug for FontFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.path.display(), self.index)
    }
}

/// ファイルに入っているフォントの数。フォントでなければ 0。
fn font_count(bytes: &[u8]) -> u32 {
    match bytes.get(..4) {
        Some(b"ttcf") => bytes
            .get(8..12)
            .and_then(|n| n.try_into().ok())
            .map_or(0, u32::from_be_bytes),
        Some(b"\0\x01\0\0" | b"OTTO" | b"true") => 1,
        _ => 0,
    }
}

/// 画像として読める形式ではなく、先頭の近くに PDF の印があるもの。
pub(crate) fn is_pdf(source: &[u8]) -> bool {
    let head = &source[..source.len().min(1024)];
    image::guess_format(head).is_err() && head.windows(5).any(|w| w == b"%PDF-")
}

/// PDF の 1 ページ目からサムネイル (JPEG) を作る。
///
/// ページの回転 (`/Rotate`) を反映し、`region` があればその範囲だけを、`spec` の枠に合わせて描く。
/// ページの寸法は px ではないので、画像と違い、枠まで拡大する。
///
/// パスワード付き・壊れている・代わりのフォントが要るものは [`Error::Image`] になる。
/// `limits` は、1 ページ目に登録された画像の寸法に使う。
pub fn render_pdf(
    source: Vec<u8>,
    spec: &Spec,
    region: Option<&Region>,
    limits: &Limits,
    fonts: &PdfFonts,
) -> Result<Vec<u8>, Error> {
    // 壊れた PDF で描画の crate が panic しても、他の「作れない」と同じエラーにする
    catch_unwind(AssertUnwindSafe(|| {
        draw_first_page(source, spec, region, limits, fonts)
    }))
    .unwrap_or_else(|_| Err(unreadable("処理が途中で止まりました")))
}

fn unreadable(reason: impl Into<String>) -> Error {
    ImageError::Decoding(DecodingError::new(
        ImageFormatHint::Name("PDF".to_string()),
        reason.into(),
    ))
    .into()
}

fn draw_first_page(
    source: Vec<u8>,
    spec: &Spec,
    region: Option<&Region>,
    limits: &Limits,
    fonts: &PdfFonts,
) -> Result<Vec<u8>, Error> {
    let pdf = Pdf::new(source).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
            unreadable("パスワードが付いています")
        }
        LoadPdfError::Decryption(_) => unreadable("暗号化の形式に対応していません"),
        LoadPdfError::Invalid => unreadable("PDF が壊れています"),
    })?;
    let page = pdf
        .pages()
        .first()
        .ok_or_else(|| unreadable("ページがありません"))?;
    check_images(page, limits)?;
    if page.raw().contains_key("Contents") && page.page_stream().is_none() {
        return Err(unreadable("1 ページ目の中身を読めません"));
    }

    let placement = Placement::new(page.render_dimensions(), spec, region)?;
    let image = draw(page, &placement, fonts)?;
    encode(DynamicImage::ImageRgb8(image), spec)
}

/// 1 ページ目に登録された画像の寸法を、展開する前に確かめる。
///
/// Form の中もたどる。同じものは 1 度だけ見る (自分を参照する Form でも終わる)。
fn check_images(page: &Page<'_>, limits: &Limits) -> Result<(), Error> {
    let mut seen = HashSet::new();
    let mut waiting = vec![page.resources().x_objects.clone()];
    while let Some(x_objects) = waiting.pop() {
        for name in x_objects.keys() {
            let Some(x_object) = x_objects.get::<Stream<'_>>(&name) else {
                continue;
            };
            if !seen.insert(x_object.obj_id()) {
                continue;
            }
            if seen.len() > MAX_X_OBJECTS {
                return Err(too_large());
            }
            let dict = x_object.dict();
            if is_name(dict, "Subtype", b"Image") {
                check_image(dict, limits)?;
                if let Some(mask) = dict.get::<Stream<'_>>("SMask") {
                    check_image(mask.dict(), limits)?;
                }
            } else if let Some(inner) = dict
                .get::<Dict<'_>>("Resources")
                .and_then(|r| r.get::<Dict<'_>>("XObject"))
            {
                waiting.push(inner);
            }
        }
    }
    Ok(())
}

fn check_image(dict: &Dict<'_>, limits: &Limits) -> Result<(), Error> {
    let side = |key| dict.get::<u32>(key).unwrap_or(0);
    let (width, height) = (side("Width"), side("Height"));
    let bytes = (u64::from(width) * u64::from(height)).saturating_mul(components(dict));
    if width.max(height) > limits.max_dimension || bytes > limits.max_alloc {
        return Err(too_large());
    }
    Ok(())
}

/// 1 画素の色の数。分からない形式は 3 とみなす。
fn components(dict: &Dict<'_>) -> u64 {
    if dict.get::<bool>("ImageMask") == Some(true) {
        return 1;
    }
    match dict.get::<Object<'_>>("ColorSpace") {
        Some(Object::Name(name)) => match name.as_ref() {
            b"DeviceGray" => 1,
            b"DeviceCMYK" => 4,
            _ => 3,
        },
        Some(Object::Array(array)) => icc_components(&array).unwrap_or(3),
        _ => 3,
    }
}

fn icc_components(color_space: &Array<'_>) -> Option<u64> {
    let mut items = color_space.flex_iter();
    let kind = items.next::<Name<'_>>()?;
    if kind.as_ref() != b"ICCBased" {
        return None;
    }
    let n = items.next::<Stream<'_>>()?.dict().get::<u32>("N")?;
    Some(u64::from(n.clamp(1, 4)))
}

fn is_name(dict: &Dict<'_>, key: &str, value: &[u8]) -> bool {
    dict.get::<Name<'_>>(key)
        .is_some_and(|name| name.as_ref() == value)
}

/// ページのどこを、どの倍率で、何 px の画像に描くか。
struct Placement {
    width: u16,
    height: u16,
    /// ページ全体の座標 (左上が原点) から、出力の px へ
    transform: Affine,
}

impl Placement {
    fn new(page: (f32, f32), spec: &Spec, region: Option<&Region>) -> Result<Self, Error> {
        let (page_w, page_h) = (f64::from(page.0), f64::from(page.1));
        if !page_w.is_finite() || !page_h.is_finite() || page_w <= 0.0 || page_h <= 0.0 {
            return Err(unreadable("ページの寸法が正しくありません"));
        }
        let [left, top, right, bottom] = match region {
            Some(region) => region_edges(region)?,
            None => [0.0, 0.0, 1.0, 1.0],
        };
        let (left, top) = (left * page_w, top * page_h);
        let (w, h) = (right * page_w - left, bottom * page_h - top);
        if w <= 0.0 || h <= 0.0 {
            return Err(Error::InvalidRegion);
        }

        let (frame_w, frame_h) = (f64::from(spec.width.max(1)), f64::from(spec.height.max(1)));
        let (fit_x, fit_y) = (frame_w / w, frame_h / h);
        let (out_w, out_h, scale_x, scale_y) = match spec.fit {
            Fit::Inside => {
                let scale = fit_x.min(fit_y);
                let out_w = (w * scale).round().max(1.0);
                let out_h = (h * scale).round().max(1.0);
                // 丸めた寸法にちょうど合わせる (端に描かれない列を残さない)
                (out_w, out_h, out_w / w, out_h / h)
            }
            Fit::Cover => {
                let scale = fit_x.max(fit_y);
                (frame_w, frame_h, scale, scale)
            }
        };
        if out_w > f64::from(u16::MAX) || out_h > f64::from(u16::MAX) {
            return Err(too_large());
        }
        let center = ((out_w - w * scale_x) / 2.0, (out_h - h * scale_y) / 2.0);
        Ok(Self {
            width: out_w as u16,
            height: out_h as u16,
            transform: Affine::translate(center)
                * Affine::scale_non_uniform(scale_x, scale_y)
                * Affine::translate((-left, -top)),
        })
    }
}

fn draw(page: &Page<'_>, placement: &Placement, fonts: &PdfFonts) -> Result<RgbImage, Error> {
    // 描けなかった部分があれば、欠けた画像を返さずにエラーにする (最初の理由を残す)
    let problem = Arc::new(OnceLock::<String>::new());
    let (font_problem, image_problem) = (problem.clone(), problem.clone());
    let fonts = fonts.clone();
    let settings = InterpreterSettings {
        font_resolver: Arc::new(move |query| match query {
            FontQuery::Standard(font) => Some(font.get_font_data()),
            // 文字の体系が分かるのは、日本語などの CID フォント
            FontQuery::Fallback(font) if font.character_collection.is_some() => {
                match fonts.load(font.is_serif) {
                    Ok(font) => Some(font),
                    Err(reason) => {
                        let _ = font_problem.set(reason);
                        None
                    }
                }
            }
            FontQuery::Fallback(font) => Some(font.pick_standard_font().get_font_data()),
        }),
        warning_sink: Arc::new(move |warning| {
            if matches!(warning, InterpreterWarning::ImageDecodeFailure) {
                let _ = image_problem.set("1 ページ目の画像を展開できません".to_string());
            }
        }),
        ..Default::default()
    };

    let mut context = RenderContext::new(placement.width, placement.height);
    render_into(
        page,
        &RenderCache::new(),
        &settings,
        &RenderSettings::default(),
        &mut context,
        placement.transform * page.initial_transform(true).to_kurbo(),
    );
    context.flush();
    if let Some(reason) = problem.get() {
        return Err(unreadable(reason));
    }

    let mut pixmap = Pixmap::new(placement.width, placement.height);
    context.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    // 背景が白なので、どの画素も不透明
    let rgb = pixmap
        .data_as_u8_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    RgbImage::from_raw(placement.width.into(), placement.height.into(), rgb)
        .ok_or_else(|| unreadable("描いた画像の大きさが合いません"))
}
