use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use worgue_thumbnail::{render, Error, Limits, MemoryStore, Region, Spec, Thumbnailer};

/// 左半分が赤、右半分が青の JPEG。
fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, _| {
        if x < width / 2 {
            Rgb([220, 30, 30])
        } else {
            Rgb([30, 30, 220])
        }
    });
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Jpeg)
        .unwrap();
    out.into_inner()
}

/// EXIF の回転 (Orientation) を付ける。
fn with_orientation(jpeg: &[u8], orientation: u8) -> Vec<u8> {
    let mut exif = b"Exif\0\0MM\0*\0\0\0\x08".to_vec();
    exif.extend([0, 1]); // 項目は 1 つ
    exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, orientation, 0, 0]);
    exif.extend([0, 0, 0, 0]);
    let length = (exif.len() + 2) as u16;
    let mut out = jpeg[..2].to_vec();
    out.extend([0xff, 0xe1]);
    out.extend(length.to_be_bytes());
    out.extend(exif);
    out.extend(&jpeg[2..]);
    out
}

fn size(bytes: &[u8]) -> (u32, u32) {
    let image = image::load_from_memory(bytes).unwrap();
    (image.width(), image.height())
}

fn thumbs() -> Thumbnailer<MemoryStore> {
    let store = MemoryStore::default();
    store.insert("private/photos/a.jpg", jpeg(2000, 1331));
    store.insert("private/photos/b.jpg", jpeg(300, 200));
    Thumbnailer::new(store, "private/thumbs")
        .preset("list", Spec::inside(640, 640))
        .preset("square", Spec::cover(240, 240))
}

#[test]
fn 枠に収める_縦横比を保つ() {
    let out = render(
        &jpeg(2000, 1331),
        &Spec::inside(640, 640),
        None,
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(size(&out), (640, 426));
}

#[test]
fn 元より大きくはしない() {
    let limits = Limits::default();
    let out = render(&jpeg(300, 200), &Spec::inside(640, 640), None, &limits).unwrap();
    assert_eq!(size(&out), (300, 200));
    // 切り抜きは枠の縦横比にだけ合わせる
    let out = render(&jpeg(300, 200), &Spec::cover(400, 400), None, &limits).unwrap();
    assert_eq!(size(&out), (200, 200));
}

#[test]
fn 中央を切り抜く() {
    let out = render(
        &jpeg(2000, 1000),
        &Spec::cover(240, 240),
        None,
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(size(&out), (240, 240));
    let image = image::load_from_memory(&out).unwrap().into_rgb8();
    assert!(image.get_pixel(10, 120)[0] > 150, "左は赤");
    assert!(image.get_pixel(230, 120)[2] > 150, "右は青");
}

#[test]
fn exif_の回転を補正する() {
    // 6 = 時計回りに 90 度回して表示する。横長の画像が縦長になり、左 (赤) が上に来る
    let source = with_orientation(&jpeg(400, 200), 6);
    let out = render(&source, &Spec::inside(100, 100), None, &Limits::default()).unwrap();
    assert_eq!(size(&out), (50, 100));
    let image = image::load_from_memory(&out).unwrap().into_rgb8();
    assert!(image.get_pixel(25, 10)[0] > 150, "上は赤");
    assert!(image.get_pixel(25, 90)[2] > 150, "下は青");
}

#[test]
fn 枠で切り抜く() {
    let region = Region {
        left: 0.5,
        top: 0.0,
        width: 0.5,
        height: 1.0,
    };
    let limits = Limits::default();
    let out = render(
        &jpeg(400, 200),
        &Spec::inside(100, 100),
        Some(&region),
        &limits,
    )
    .unwrap();
    assert_eq!(size(&out), (100, 100));
    let image = image::load_from_memory(&out).unwrap().into_rgb8();
    assert!(image.get_pixel(5, 50)[2] > 150, "右半分だけなので左端も青");

    // はみ出した分は切り詰める
    let outside = Region {
        left: 0.75,
        top: -0.5,
        width: 0.5,
        height: 1.0,
    };
    let out = render(
        &jpeg(400, 200),
        &Spec::inside(400, 400),
        Some(&outside),
        &limits,
    )
    .unwrap();
    assert_eq!(size(&out), (100, 100));

    let empty = Region {
        left: 1.2,
        top: 0.0,
        width: 0.5,
        height: 1.0,
    };
    let err = render(
        &jpeg(400, 200),
        &Spec::inside(100, 100),
        Some(&empty),
        &limits,
    );
    assert!(matches!(err, Err(Error::InvalidRegion)));
}

#[test]
fn 大きすぎる画像と壊れた画像は読まない() {
    let limits = Limits {
        max_dimension: 1000,
        ..Limits::default()
    };
    let err = render(&jpeg(2000, 100), &Spec::inside(100, 100), None, &limits);
    assert!(matches!(err, Err(Error::Image(_))));
    let err = render(
        b"not an image",
        &Spec::inside(100, 100),
        None,
        &Limits::default(),
    );
    assert!(matches!(err, Err(Error::Image(_))));
}

#[test]
fn key_の規則() {
    let thumbs = thumbs();
    let key = thumbs.key("private/photos/a.jpg", "list", None).unwrap();
    let (dir, file) = key.rsplit_once('/').unwrap();
    assert_eq!(dir, "private/thumbs/private/photos/a.jpg");
    assert!(
        file.starts_with("list-") && file.ends_with(".jpg"),
        "{file}"
    );
    assert_eq!(file.len(), "list-".len() + 12 + ".jpg".len());

    // 設定を変えると別の key になる
    let changed = Thumbnailer::new(MemoryStore::default(), "private/thumbs")
        .preset("list", Spec::inside(800, 800));
    assert_ne!(
        key,
        changed.key("private/photos/a.jpg", "list", None).unwrap()
    );

    assert!(matches!(
        thumbs.key("private/photos/a.jpg", "huge", None),
        Err(Error::UnknownPreset(_))
    ));
}

#[tokio::test]
async fn 最初は作って保存し_次からは保存済みを返す() {
    let thumbs = thumbs();
    let first = thumbs
        .get_or_create("private/photos/a.jpg", "list")
        .await
        .unwrap();
    assert!(first.created);
    assert_eq!(size(&first.bytes), (640, 426));
    assert!(thumbs.store().keys().contains(&first.key));

    let second = thumbs
        .get_or_create("private/photos/a.jpg", "list")
        .await
        .unwrap();
    assert!(!second.created);
    assert_eq!(second.bytes, first.bytes);
    assert_eq!(second.etag, first.etag);
    assert!(first.etag.starts_with('"') && first.etag.ends_with('"'));
}

#[tokio::test]
async fn 知らない段と無い元画像はエラー() {
    let thumbs = thumbs();
    let err = thumbs.get_or_create("private/photos/a.jpg", "huge").await;
    assert!(matches!(err, Err(Error::UnknownPreset(_))));
    let err = thumbs
        .get_or_create("private/photos/none.jpg", "list")
        .await;
    assert!(matches!(err, Err(Error::SourceNotFound(_))));
    assert_eq!(thumbs.store().keys().len(), 2, "何も保存しない");
}

#[tokio::test]
async fn 切り抜きは枠ごとに別の_key() {
    let thumbs = thumbs();
    let region = |left| Region {
        left,
        top: 0.0,
        width: 0.25,
        height: 0.5,
    };
    let a = thumbs
        .get_or_create_region("private/photos/a.jpg", "square", region(0.0))
        .await
        .unwrap();
    let b = thumbs
        .get_or_create_region("private/photos/a.jpg", "square", region(0.5))
        .await
        .unwrap();
    assert_ne!(a.key, b.key);
    assert_eq!(size(&a.bytes), (240, 240));
}

#[tokio::test]
async fn purge_はその元画像の分だけ消す() {
    let thumbs = thumbs();
    // 名前が前方一致する別の画像
    thumbs
        .store()
        .insert("private/photos/a.jpg2", jpeg(100, 100));
    for source in [
        "private/photos/a.jpg",
        "private/photos/a.jpg2",
        "private/photos/b.jpg",
    ] {
        thumbs.get_or_create(source, "list").await.unwrap();
    }
    thumbs
        .get_or_create("private/photos/a.jpg", "square")
        .await
        .unwrap();

    assert_eq!(thumbs.purge("private/photos/a.jpg").await.unwrap(), 2);
    let left: Vec<_> = thumbs
        .store()
        .keys()
        .into_iter()
        .filter(|k| k.starts_with("private/thumbs/"))
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.iter().all(|k| !k.contains("/a.jpg/")));
}

#[tokio::test]
async fn warm_は全部の段を作り_失敗は記録して続ける() {
    let thumbs = thumbs();
    thumbs
        .store()
        .insert("private/photos/broken.jpg", b"x".to_vec());
    let sources = [
        "private/photos/a.jpg",
        "private/photos/broken.jpg",
        "private/photos/b.jpg",
    ];
    let report = thumbs.warm(sources).await.unwrap();
    assert_eq!((report.created, report.existing), (4, 0));
    assert_eq!(report.failed.len(), 2);
    assert!(report.failed.iter().all(|(k, _)| k.ends_with("broken.jpg")));

    let again = thumbs.warm(sources).await.unwrap();
    assert_eq!((again.created, again.existing), (0, 4));
}

#[tokio::test]
async fn cleanup_は元の無いものと設定の古いものを消す() {
    let store = MemoryStore::default();
    store.insert("private/photos/a.jpg", jpeg(800, 600));
    store.insert("private/photos/gone.jpg", jpeg(800, 600));
    let old = Thumbnailer::new(store, "private/thumbs")
        .preset("list", Spec::inside(320, 320))
        .preset("dropped", Spec::inside(100, 100));
    old.warm(["private/photos/a.jpg", "private/photos/gone.jpg"])
        .await
        .unwrap();

    // 段の設定を変え、1 つ消し、元画像を 1 つ消した
    let store = MemoryStore::default();
    for key in old.store().keys() {
        if key != "private/photos/gone.jpg" {
            store.insert(&key, b"x".to_vec());
        }
    }
    store.insert("private/photos/a.jpg", jpeg(800, 600));
    let thumbs = Thumbnailer::new(store, "private/thumbs")
        .preset("list", Spec::inside(640, 640))
        .preset("square", Spec::cover(240, 240));
    thumbs
        .get_or_create("private/photos/a.jpg", "list")
        .await
        .unwrap();
    let region = Region {
        left: 0.0,
        top: 0.0,
        width: 0.5,
        height: 0.5,
    };
    thumbs
        .get_or_create_region("private/photos/a.jpg", "square", region)
        .await
        .unwrap();

    let dry = thumbs.cleanup(false).await.unwrap();
    assert_eq!(dry.kept, 2);
    assert_eq!(dry.stale.len(), 4, "{:?}", dry.stale);
    assert!(dry.orphaned.is_empty());
    assert_eq!(
        thumbs.store().keys().len(),
        1 + 4 + 2,
        "確認だけなら消さない"
    );

    thumbs.cleanup(true).await.unwrap();
    assert_eq!(thumbs.store().keys().len(), 1 + 2);

    // 元画像が無くなったもの
    thumbs
        .store()
        .insert("private/photos/gone.jpg", jpeg(800, 600));
    thumbs
        .get_or_create("private/photos/gone.jpg", "list")
        .await
        .unwrap();
    let store = thumbs.store();
    Store::delete(store, "private/photos/gone.jpg")
        .await
        .unwrap();
    let report = thumbs.cleanup(true).await.unwrap();
    assert_eq!(report.orphaned.len(), 1);
    assert_eq!(report.kept, 2);
}

use worgue_thumbnail::Store;
