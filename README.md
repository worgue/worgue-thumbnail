# worgue-thumbnail

S3 などに置いた画像から、サムネイルを作って保存・配信する crate です
(Django の sorl-thumbnail の axum 版)。

- 使う側は **名前付きの段 (preset)** を定義し、元画像の key と段の名前で取り出す
- 作るのは最初に取り出したとき。2 回目からは保存済みを返す
- 記録の表は持たない。保存先の key の規則だけで管理する
- 出力は JPEG。EXIF の回転を補正し、元の画像より大きくはしない

## 使い方

```toml
worgue-thumbnail = { git = "https://github.com/worgue/worgue-thumbnail.git", tag = "0.1.0", features = ["s3", "axum"] }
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

## feature

| feature | 中身 |
|---|---|
| `s3` | `S3Store` (`aws-sdk-s3`) |
| `axum` | `http::response` (ETag / 304 / Cache-Control) |
| `png` / `webp` | 入力の形式を足す (JPEG は常に読める) |

## 開発

[just](https://github.com/casey/just) のレシピで回す (一覧は `just`)。

```bash
just install  # 開発用のツールと hook を入れる (最初に 1 回)
just fmt      # 整形
just lint     # clippy (warning もエラー扱い)
just test     # テスト (全部の feature)
```

テストは S3 につながない (`MemoryStore` を使う)。変更の履歴は [CHANGELOG.md](CHANGELOG.md)。

## ライセンス

[MIT](LICENSE)
