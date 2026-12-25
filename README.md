# worgue-thumbnail

S3 などに置いた画像から、サムネイルを作って保存・配信する crate です
(Django の sorl-thumbnail の axum 版)。

- 使う側は **名前付きの段 (preset)** を定義し、元画像の key と段の名前で取り出す
- 作るのは最初に取り出したとき。2 回目からは保存済みを返す
- 記録の表は持たない。保存先の key の規則だけで管理する
- 出力は JPEG。EXIF の回転を補正し、元の画像より大きくはしない
- feature `pdf` を付けると、PDF の 1 ページ目からも作る ([PDF](#pdf))

## 使い方

```toml
worgue-thumbnail = { git = "https://github.com/worgue/worgue-thumbnail.git", tag = "0.1.1", features = ["s3", "axum"] }
```

```rust
use worgue_thumbnail::{S3Store, Spec, Thumbnailer};

let thumbs = Thumbnailer::new(S3Store::new(client, bucket), "private/thumbs")
    .preset("list", Spec::inside(640, 640))    // 枠に収める
    .preset("square", Spec::cover(240, 240));  // 中央を切り抜く

// 配信 (axum のハンドラの中。認証はアプリ側で済ませる)
let thumbnail = thumbs.get_or_create("private/photos/a.jpg", "list").await?;
let response = worgue_thumbnail::http::response(thumbnail, &headers, "private, max-age=3600");
```

| sorl-thumbnail | この crate |
|---|---|
| `get_thumbnail(img, "640x640")` | `get_or_create(key, "list")` (寸法は段の定義に書く) |
| `crop="center"` | `Spec::cover` |
| `quality=85` | `Spec::quality` (既定 80) |
| KVStore (DB の表) | 無し (key の規則) |
| `thumbnail cleanup` | `cleanup(delete)` |
| `thumbnail clear` / `delete(img)` | `purge(key)` |
| (無し) | `warm(keys)` (まとめて作る) |

## key の規則

```
<prefix>/<元の key>/<段>-<設定のハッシュ>.jpg
<prefix>/<元の key>/<段>-<設定のハッシュ>-r<枠のハッシュ>.jpg   (切り抜き)
```

段の寸法・合わせ方・品質を変えるとハッシュが変わり、古いものは読まれなくなる。
残った古いものは `cleanup` で消す。

## 守ること

- **URL などの外からの入力で寸法を受けない**。段の名前だけを受け、知らない名前は 404 にする。
  寸法を受けると、寸法を変えて叩くだけで加工と保存が増え続ける
- **元画像を差し替え・削除するときは `purge` を呼ぶ**。key は元画像の中身を見ていないので、
  呼ばないと前の画像のサムネイルが返り続ける
- **`prefix` は元画像の置き場所と重ねない**
- S3 の権限に `s3:ListBucket` が要る。無いと、保存済みが無いときに S3 が 404 ではなく 403 を返す
- 加工は `spawn_blocking` で行い、終わるまで待つ (Lambda で投げっぱなしにしない)
- **大きな元画像が来うるなら `max_source_bytes` を設定する**。超えるものは、全部を読む前に
  `Error::Image` で断る (設定しなければ断らない)。自作の `Store` で使うときは
  `Store::get_limited` の実装が要る (無いと `Error::Store` になる)
- **`Limits::max_alloc` は、環境のメモリより十分に小さくする**。展開した後の画素の大きさ
  (幅 x 高さ x 1 画素のバイト数) の上限 (既定 512 MiB) で、JPEG・PNG・WebP と、PDF の 1 ページ目の
  画像に効く。超えるものは、展開する前に `Error::Image` で断る。元のファイル、展開の途中の作業領域
  (プログレッシブ JPEG・WebP)、回転・縮小の作業領域は含まない。PNG は付属の情報が大きいと、
  画素が上限以内でも断ることがある

## feature

| feature | 中身 |
|---|---|
| `s3` | `S3Store` (`aws-sdk-s3`) |
| `axum` | `http::response` (ETag / 304 / Cache-Control) |
| `png` / `webp` | 入力の形式を足す (JPEG は常に読める) |
| `pdf` | PDF の 1 ページ目から作る (Rust 1.92 以上) |

## PDF

feature `pdf` を付けると、PDF の 1 ページ目からサムネイルを作る。描画は純粋な Rust の
[hayro](https://github.com/LaurenzV/hayro) で行い、外部のライブラリは要らない。
呼び方は画像と同じで、PDF かどうかは中身で見分ける。

フォントが埋め込まれていない日本語の PDF のために、日本語のフォントを入れてパスを渡す。
渡さないと、そうした PDF はエラーになる (文字の消えたサムネイルを保存しないため)。
`debian:bookworm-slim` なら、IPAex フォントの package を使える。

```dockerfile
RUN apt-get update \
    && apt-get install -y --no-install-recommends fonts-ipaexfont-gothic fonts-ipaexfont-mincho \
    && rm -rf /var/lib/apt/lists/*
```

```rust
use worgue_thumbnail::{Limits, PdfFonts, S3Store, Spec, Thumbnailer};

let fonts = PdfFonts::default()
    .sans("/usr/share/fonts/opentype/ipaexfont-gothic/ipaexg.ttf", 0)
    .serif("/usr/share/fonts/opentype/ipaexfont-mincho/ipaexm.ttf", 0);
let thumbs = Thumbnailer::new(S3Store::new(client, bucket), "private/thumbs")
    .preset("list", Spec::inside(640, 640))
    .pdf_fonts(fonts)
    .max_source_bytes(60 * 1024 * 1024)
    .limits(Limits { max_alloc: 80 * 1024 * 1024, ..Limits::default() });
```

作れないもの (パスワード付き・壊れている・フォントが要る・大きすぎる) は、画像と同じ
`Error::Image` になり、何も保存しない。理由はエラーの文に入る。

### 別の Lambda に分ける

信頼できない PDF を受けるなら、サムネイルの作成を画面の応答とは別の Lambda に分ける。画面側は
その Lambda を同期で呼び、`get_or_create` で保存されたものを S3 から読む。呼び出しの失敗・時間切れ・
関数のエラー (メモリ超過を含む) のときは、画面側が代わりの画像 (fallback) を返す。
両側のコード例と注意点は [docs/pdf-lambda.md](docs/pdf-lambda.md)。

### メモリの目安

1 ページ目の画像を全画素展開するので、画像の大きさで決まる。開発環境 (aarch64) で、枠 640x640 の
1 件を別プロセスで描いたときの最大メモリ (原本を含む)。Lambda では測っていない。

| 1 ページ目 (画像はベースラインの JPEG) | 最大メモリ |
|---|---|
| 日本語の文字と図形 (フォントの埋め込みなし) | 25 MB |
| 12 MP の画像 (4000x3000) | 40 MB (60 MB のファイルでは 97 MB) |
| 48 MP の画像 (8000x6000) | 157 MB |
| 108 MP の画像 (12000x9000)・57 MB のファイル | 370 MB |

プログレッシブ JPEG は、展開の途中で 2〜3 倍を使う (24 MP で最大 226 MB、48 MP で最大 449 MB)。

PDF では、`Limits::max_alloc` を 1 ページ目の画像の「幅 x 高さ x 色の数」と比べる (JPEG の方式は見ない)。
既定 (512 MB) では 108 MP も描くので、メモリが 512 MB の環境では下げる。上の例の 80 MiB なら
24 MP の RGB まで通る。プログレッシブ JPEG が来ないと分かっていれば、160 MiB (48 MP まで) にできる。

### 制約

- 1 ページ目だけ。ページの寸法は px ではないので、画像と違い、枠まで拡大する
- 1 ページ目に読めない部分 (本文・画像・フォント) があると、欠けた画像を作らずエラーにする
- 渡したフォントに無い字は欠ける。フォントを変えても、保存済みは作り直されない (`purge` する)
- 壊れていても、修復して 1 ページ目を描けるものは作る (圧縮された本文が途中で切れているものは、
  読めたところまで描くことがある)
- 寸法の検査は、ページに登録された画像 (Form の中を含む) が対象。使われない画像でも断り、
  本文に直接書かれた画像や、パターンの中の画像は見ない
- **メモリや時間を使い切るように作られた PDF は止められない** (数 KB のファイルでもありうる)。
  プロセスごと落ちるので、信頼できない PDF を受けるなら、サムネイルの作成を画面の応答とは別の
  プロセスや Lambda に分ける ([別の Lambda に分ける](#別の-lambda-に分ける))
- 描画の途中の panic は `Error::Image` にするが、`panic = "abort"` のビルドではプロセスごと落ちる

## 開発

[just](https://github.com/casey/just) のレシピで回す (一覧は `just`)。

```bash
just install  # 開発用のツールと hook を入れる (最初に 1 回)
just fmt      # 整形
just lint     # clippy (warning もエラー扱い)
just test     # テスト (全部の feature)
```

テストは S3 につながない (`MemoryStore` を使う)。実際の S3 で `S3Store` を確かめるときは、空の bucket を
作り、AWS の認証情報と region を環境変数に入れて `S3_CHECK_BUCKET=<bucket> just test --test s3 -- --ignored`
を回す。bucket は自動では消えないので、終わったら消す (途中で落ちたときは、残った object を先に消す)。
変更の履歴は [CHANGELOG.md](CHANGELOG.md)。

## ライセンス

[MIT](LICENSE)
