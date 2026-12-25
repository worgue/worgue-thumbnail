//! 見本は `tests/fixtures/pdf/make.py` で作る。
#![cfg(feature = "pdf")]

use image::{ImageError, RgbImage};
use worgue_thumbnail::{
    render_pdf, Error, Limits, MemoryStore, PdfFonts, Region, Spec, Thumbnailer,
};

/// 手で書いた PDF。3 番が 200x200 のページ (`page` はその中身)、4 番からが `objects`。
fn raw(kids: &str, page: &str, objects: &[&str]) -> Vec<u8> {
    let mut out = format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
         2 0 obj<</Type/Pages/Kids[{kids}]/Count 2>>endobj\n\
         3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]{page}>>endobj\n"
    );
    for (i, object) in objects.iter().enumerate() {
        out += &format!("{} 0 obj{object}endobj\n", i + 4);
    }
    (out + "trailer<</Root 1 0 R/Size 9>>\n%%EOF").into_bytes()
}

fn path(name: &str) -> String {
    format!("{}/tests/fixtures/pdf/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn pdf(name: &str) -> Vec<u8> {
    std::fs::read(path(&format!("{name}.pdf"))).unwrap()
}

fn fonts() -> PdfFonts {
    PdfFonts::default()
        .sans(path("sans.ttf"), 0)
        .serif(path("serif.ttf"), 0)
}

fn try_render(source: Vec<u8>, spec: Spec, fonts: &PdfFonts) -> Result<RgbImage, Error> {
    render_pdf(source, &spec, None, &Limits::default(), fonts).map(|jpeg| decode(&jpeg))
}

fn draw(name: &str, spec: Spec) -> RgbImage {
    try_render(pdf(name), spec, &fonts()).unwrap()
}

fn decode(jpeg: &[u8]) -> RgbImage {
    image::load_from_memory(jpeg).unwrap().into_rgb8()
}

/// 画素の色の名前 (JPEG の誤差があるので大まかに見る)。
fn color(image: &RgbImage, x: u32, y: u32) -> &'static str {
    match image.get_pixel(x, y).0.map(|c| c > 128) {
        [true, false, false] => "赤",
        [false, true, false] => "緑",
        [false, false, true] => "青",
        [false, false, false] => "黒",
        [true, true, true] => "白",
        _ => "他",
    }
}

/// 100 px の字の枠を 4 つに分け、黒い場所を返す (左上・右上・左下・右下)。
fn glyph(image: &RgbImage, left: u32, top: u32) -> [bool; 4] {
    [(25, 25), (75, 25), (25, 75), (75, 75)].map(|(x, y)| color(image, left + x, top + y) == "黒")
}

const LEFT_TOP: [bool; 4] = [true, false, false, false];
const RIGHT_TOP: [bool; 4] = [false, true, false, false];
const LEFT_BOTTOM: [bool; 4] = [false, false, true, false];
const RIGHT_BOTTOM: [bool; 4] = [false, false, false, true];

/// 「作れない」と分かるエラーの理由。
fn reason(result: Result<RgbImage, Error>) -> String {
    match result.unwrap_err() {
        Error::Image(e @ ImageError::Decoding(_)) => e.to_string(),
        e => panic!("違う種類のエラー: {e:?}"),
    }
}

#[test]
fn 画像を束ねた_pdf_の_1_ページ目を描く() {
    // ページは 200x150。画像と違い、枠まで拡大する
    let image = draw("photos", Spec::inside(640, 640));
    assert_eq!(image.dimensions(), (640, 480));
    assert_eq!(color(&image, 5, 5), "赤");
    assert_eq!(color(&image, 634, 474), "青");

    let image = draw("photos", Spec::cover(100, 200));
    assert_eq!(image.dimensions(), (100, 200));
    for y in [2, 197] {
        assert_eq!(color(&image, 40, y), "赤");
        assert_eq!(color(&image, 60, y), "青");
    }
}

#[test]
fn 範囲だけを描く() {
    let draw = |left, width, spec: Spec| {
        let region = Region {
            left,
            top: 0.0,
            width,
            height: 1.0,
        };
        let limits = Limits::default();
        render_pdf(pdf("photos"), &spec, Some(&region), &limits, &fonts()).map(|j| decode(&j))
    };
    // 右半分は 100x150。はみ出した分は切り詰める
    for width in [0.5, 3.0] {
        let image = draw(0.5, width, Spec::inside(300, 300)).unwrap();
        assert_eq!(image.dimensions(), (200, 300));
        assert_eq!(color(&image, 3, 150), "青");
        assert_eq!(color(&image, 196, 150), "青");
    }
    let image = draw(0.0, 0.5, Spec::cover(80, 80)).unwrap();
    assert_eq!(image.dimensions(), (80, 80));
    assert_eq!(color(&image, 77, 40), "赤");

    for (left, width) in [(1.0, 0.5), (0.0, 0.0), (f64::NAN, 1.0)] {
        let result = draw(left, width, Spec::inside(300, 300));
        assert!(
            matches!(result, Err(Error::InvalidRegion)),
            "{left} {width}"
        );
    }
}

#[test]
fn 日本語の文字と図形を描く() {
    // 埋め込みのフォントを使うので、代わりのフォントは要らない
    let spec = Spec::inside(300, 400);
    let image = try_render(pdf("text_embedded"), spec, &PdfFonts::default()).unwrap();
    assert_eq!(image.dimensions(), (300, 400));
    assert_eq!(color(&image, 30, 30), "赤");
    assert_eq!(color(&image, 90, 30), "白");
    // 1 文字の枠は、左下の (50, 200) から 100x100 (字の下端は 12 下がる)
    assert_eq!(glyph(&image, 50, 112), LEFT_TOP);
    assert_eq!(glyph(&image, 150, 112), RIGHT_BOTTOM);
}

#[test]
fn 埋め込みの無い日本語は代わりのフォントで描く() {
    for name in ["text_utf16", "text_sjis"] {
        // 上がゴシック、下が明朝
        let image = draw(name, Spec::inside(300, 400));
        assert_eq!(glyph(&image, 50, 62), LEFT_TOP, "{name}");
        assert_eq!(glyph(&image, 150, 62), RIGHT_BOTTOM, "{name}");
        assert_eq!(glyph(&image, 50, 212), LEFT_BOTTOM, "{name}");
        assert_eq!(glyph(&image, 150, 212), RIGHT_TOP, "{name}");

        // 片方だけなら、どちらにもそれを使う
        let one = PdfFonts::default().serif(path("serif.ttf"), 0);
        let image = try_render(pdf(name), Spec::inside(300, 400), &one).unwrap();
        assert_eq!(glyph(&image, 50, 62), LEFT_BOTTOM, "{name}");
        assert_eq!(glyph(&image, 50, 212), LEFT_BOTTOM, "{name}");
    }
}

#[test]
fn 代わりのフォントが使えなければエラーにする() {
    let cases = [
        (PdfFonts::default(), "PdfFonts"),
        (PdfFonts::default().sans(path("none.ttf"), 0), "読めません"),
        // フォントではないファイル・無い番号・途中で切れたもの
        (
            PdfFonts::default().sans(path("make.py"), 0),
            "使えないフォント",
        ),
        (
            PdfFonts::default().sans(path("sans.ttf"), 1),
            "使えないフォント",
        ),
    ];
    for (fonts, expected) in cases {
        let reason = reason(try_render(pdf("text_utf16"), Spec::inside(99, 99), &fonts));
        assert!(reason.contains(expected), "{reason}");
    }
}

#[test]
fn ページの回転を反映する() {
    // 元は 300x400 で、左上が赤
    for (name, size, red) in [
        ("rotate_90", (400, 300), (370, 30)),
        ("rotate_180", (300, 400), (270, 370)),
        ("rotate_270", (400, 300), (30, 270)),
    ] {
        let image = draw(name, Spec::inside(400, 400));
        assert_eq!(image.dimensions(), size, "{name}");
        let (right, bottom) = (size.0 - 30, size.1 - 30);
        for corner in [(30, 30), (right, 30), (30, bottom), (right, bottom)] {
            let expected = if corner == red { "赤" } else { "白" };
            assert_eq!(
                color(&image, corner.0, corner.1),
                expected,
                "{name} {corner:?}"
            );
        }
    }
}

#[test]
fn 作れない_pdf_は理由の分かるエラーにする() {
    // 1 ページ目より前で切れたもの
    let whole = pdf("photos");
    let page = whole.windows(10).position(|w| w == b"/Type /Pag").unwrap();
    for (name, source, expected) in [
        ("rc4", pdf("password_rc4"), "パスワード"),
        ("aes256", pdf("password_aes256"), "パスワード"),
        ("印だけ", b"%PDF-".to_vec(), "壊れています"),
        ("途中まで", whole[..page].to_vec(), "壊れています"),
        ("0 ページ", raw("", "", &[]), "ページがありません"),
        // 読めるのは 2 ページ目だけ
        (
            "1 ページ目",
            raw("9 0 R 3 0 R", "", &[]),
            "1 ページ目を読めません",
        ),
        ("画像", pdf("broken_image"), "画像を展開できません"),
        ("中身", pdf("broken_contents"), "中身を読めません"),
    ] {
        let reason = reason(try_render(source, Spec::inside(100, 100), &fonts()));
        assert!(reason.contains(expected), "{name}: {reason}");
    }
}

#[test]
fn 大きすぎる画像は描く前に断る() {
    let limits = Limits::default();
    let dimension = |max_dimension| Limits {
        max_dimension,
        ..limits
    };
    let alloc = |max_alloc| Limits {
        max_alloc,
        ..limits
    };
    // 画像は 400x300 の RGB。Form の中にあるものも見る
    for name in ["photos", "photo_in_form"] {
        let draw = |limits| render_pdf(pdf(name), &Spec::inside(9, 9), None, &limits, &fonts());
        assert!(draw(dimension(400)).is_ok(), "{name}");
        assert!(draw(alloc(360_000)).is_ok(), "{name}");
        for limits in [dimension(399), alloc(359_999)] {
            let result = draw(limits);
            assert!(
                matches!(result, Err(Error::Image(ImageError::Limits(_)))),
                "{name}"
            );
        }
    }
    // 寸法を 60000x60000 と偽るもの・出力の枠が大きすぎるもの
    for (name, spec) in [
        ("huge_image", Spec::inside(100, 100)),
        ("photos", Spec::inside(70_000, 70_000)),
    ] {
        let result = try_render(pdf(name), spec, &fonts());
        assert!(
            matches!(result, Err(Error::Image(ImageError::Limits(_)))),
            "{name}"
        );
    }
}

#[test]
fn 分かれた本文は全部を読めるときだけ描く() {
    let good = "<</Length 27>>stream\n1 0 0 rg 0 0 200 200 re f  \nendstream";
    let bad = "<</Length 3/Filter/DCTDecode>>stream\nxxx\nendstream";
    let draw = |contents, objects: &[&str]| {
        let source = raw("3 0 R", contents, objects);
        try_render(source, Spec::inside(50, 50), &fonts())
    };
    let image = draw("/Contents[4 0 R 5 0 R]", &[good, good]).unwrap();
    assert_eq!(color(&image, 25, 25), "赤");
    // 一部を展開できない・参照先が無い
    for contents in [
        "/Contents[4 0 R 5 0 R]",
        "/Contents[4 0 R 8 0 R]",
        "/Contents 8 0 R",
    ] {
        let reason = reason(draw(contents, &[good, bad]));
        assert!(reason.contains("中身を読めません"), "{contents}: {reason}");
    }
}

#[test]
fn 画像の寸法の検査は略した名前とマスクも見る() {
    let image = |keys: &str| {
        format!(
            "<</Type/XObject/Subtype/Image{keys}/BitsPerComponent 8/Length 1>>stream\nx\nendstream"
        )
    };
    let small = "/Width 1/Height 1/ColorSpace/DeviceGray";
    let big = image("/Width 60000/Height 60000/ColorSpace/DeviceGray");
    for (name, first) in [
        ("略した名前", image("/W 60000/H 60000/CS/G")),
        ("Mask", image(&format!("{small}/Mask 5 0 R"))),
        ("SMask", image(&format!("{small}/SMask 5 0 R"))),
    ] {
        let page = "/Resources<</XObject<</Im 4 0 R>>>>";
        let source = raw("3 0 R", page, &[&first, &big]);
        let result = try_render(source, Spec::inside(50, 50), &fonts());
        assert!(
            matches!(result, Err(Error::Image(ImageError::Limits(_)))),
            "{name}"
        );
    }
}

#[test]
fn 極端な_pdf_でも戻ってくる() {
    for name in ["self_form", "mediabox_huge", "mediabox_thin"] {
        for spec in [Spec::inside(100, 100), Spec::cover(100, 100)] {
            // 成功とエラーのどちらでもよい
            let _ = try_render(pdf(name), spec, &fonts());
        }
    }
}

#[tokio::test]
async fn 保存先の_pdf_から作って保存する() {
    let store = MemoryStore::default();
    store.insert("a.pdf", pdf("text_utf16"));
    store.insert("password.pdf", pdf("password_rc4"));
    let thumbs = Thumbnailer::new(store, "thumbs")
        .preset("list", Spec::inside(320, 320))
        .pdf_fonts(fonts());

    let first = thumbs.get_or_create("a.pdf", "list").await.unwrap();
    assert!(first.created);
    assert_eq!(decode(&first.bytes).dimensions(), (240, 320));
    let second = thumbs.get_or_create("a.pdf", "list").await.unwrap();
    assert!(!second.created);
    assert_eq!(first.bytes, second.bytes);

    // 作れないものは何も保存しない
    let result = thumbs.get_or_create("password.pdf", "list").await;
    assert!(matches!(result, Err(Error::Image(_))));
    assert_eq!(
        thumbs.store().keys(),
        ["a.pdf", "password.pdf", first.key.as_str()]
    );
}
