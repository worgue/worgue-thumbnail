# Changelog

変更を入れたら `[Unreleased]` に書き、破壊的変更は **破壊的** と明記する
(SemVer。1.0 未満は minor が破壊的変更の扱い)。リリース時に `[Unreleased]` の中身を版の節へ移す。
`release.yml` がその節を GitHub Release の本文にする。

## [Unreleased]

### Changed

- 開発環境: 実際の S3 で `S3Store` を確かめるテスト (`tests/s3.rs`) を追加。通常のテストと CI では
  動かない (crate の動作は変わらない)
- 開発環境: 依存の crate のビルドキャッシュを CI で作り、開発用の VM で読む。VM と CI の rustc を
  揃えるため、`rust-toolchain.toml` の版を 1.101.0 に固定する (crate の動作は変わらない)

## [0.1.1](https://github.com/worgue/worgue-thumbnail/releases/tag/0.1.1) - 2026-12-25

### Added

- feature `pdf`: PDF の 1 ページ目からサムネイルを作る (`render_pdf`、`Thumbnailer` は中身で見分ける)。
  フォントの埋め込みが無い日本語の PDF には `PdfFonts` を `Thumbnailer::pdf_fonts` で渡す。
  Rust 1.92 以上が要る
- 元画像を全部読む前に大きさで断る `Thumbnailer::max_source_bytes` と、そのための
  `Store::get_limited` (既定の実装はエラーを返す。上限を設定したときだけ呼ばれる)
- 文書: PDF のサムネイルの作成を別の Lambda に分け、失敗したら呼び出し元が代わりの画像を返す構成と
  コード例 (`docs/pdf-lambda.md`)。crate の動作は変わらない

### Changed

- 開発環境: `just install` と `rust-toolchain.toml` を追加 (crate の動作は変わらない)
- CI: Dependabot の PR の自動 merge に使う GitHub App の ID を設定 (crate の動作は変わらない)
- 開発環境: forge の kit に `codex` を追加し、`target` の overlay を外す (crate の動作は変わらない)

### Fixed

- `Limits::max_alloc` が、画像 (JPEG・PNG・WebP) の展開で効いていなかったのを直した。展開した後の
  画素の大きさが上限を超える画像は、展開する前に `Error::Image` で断る。既定 (512 MiB) を超える画像
  (例: 12000x12000 の RGBA) は、これまで作れていたものもエラーになる

## [0.1.0](https://github.com/worgue/worgue-thumbnail/releases/tag/0.1.0) - 2026-12-25

### Added

- 名前付きの段 (preset) でサムネイルを作って保存する `Thumbnailer`
  (`get_or_create` / `get_or_create_region` / `warm` / `purge` / `cleanup`)
- 画像の加工 `render` (枠に収める・中央の切り抜き・範囲の切り抜き・EXIF の回転の補正。出力は JPEG)
- 保存先の trait `Store` と、メモリ上の実装 `MemoryStore`
- feature `s3`: S3 の実装 `S3Store`
- feature `axum`: ETag / 304 / Cache-Control つきの応答 `http::response`
- feature `png` / `webp`: 入力の形式の追加
