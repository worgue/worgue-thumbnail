//! 画像のサムネイルを作って保存・配信する (Django の sorl-thumbnail の axum 版)。
//!
//! - 使う側は **名前付きの段 (preset)** を定義し、元画像の key と段の名前で取り出す。
//!   URL などの外からの入力で任意の寸法を受けない (寸法を変えて叩くだけで加工と保存が増えるため)
//! - 作るのは **最初に取り出したとき** (sorl と同じ遅延生成)。2 回目からは保存済みを返す
//! - 記録の表は持たない。保存先の key の規則だけで管理する
//!   (`<prefix>/<元の key>/<段>-<設定のハッシュ>.jpg`)
//! - feature `pdf` を付けると、PDF の 1 ページ目からも作る
//! - 元画像を差し替え・削除するときは [`Thumbnailer::purge`] を呼ぶ
//!
//! ```no_run
//! # async fn f() -> Result<(), worgue_thumbnail::Error> {
//! use worgue_thumbnail::{MemoryStore, Spec, Thumbnailer};
//!
//! let thumbs = Thumbnailer::new(MemoryStore::default(), "private/thumbs")
//!     .preset("list", Spec::inside(640, 640));
//! let thumb = thumbs.get_or_create("private/photos/a.jpg", "list").await?;
//! # Ok(()) }
//! ```

mod error;
#[cfg(feature = "axum")]
pub mod http;
#[cfg(feature = "pdf")]
mod pdf;
mod render;
#[cfg(feature = "s3")]
mod s3;
mod spec;
mod store;
mod thumbnailer;

pub use error::Error;
#[cfg(feature = "pdf")]
pub use pdf::{render_pdf, PdfFonts};
pub use render::{render, Limits};
#[cfg(feature = "s3")]
pub use s3::S3Store;
pub use spec::{Fit, Region, Spec};
pub use store::{Limited, MemoryStore, Store, StoreError};
pub use thumbnailer::{CleanupReport, Thumbnail, Thumbnailer, WarmReport};
