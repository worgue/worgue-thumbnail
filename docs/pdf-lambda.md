# PDF のサムネイルを別の Lambda で作る

メモリや時間を使い切るように作られた PDF は、プロセスごと落とす ([README の制約](../README.md#制約))。
サムネイルの作成を画面の応答とは別の Lambda に分けると、落ちるのはその Lambda だけになり、
画面側は代わりの画像 (fallback) を返せる。

## 構成

1. 画面側は、保存済みのサムネイルがあれば、S3 から読んで返す
2. 無ければ、サムネイル用 Lambda を同期で呼ぶ
3. サムネイル用 Lambda は、`get_or_create` で作って S3 に保存する。画像は応答に入れない
   (同期の応答には 6 MB の上限がある)
4. 画面側は、保存されたサムネイルを S3 から読んで返す
5. 途中のどこで失敗しても、画面側は fallback 画像を返す

下のコードは、crate の外の project で型検査 (`cargo check`) だけを通したもの。Lambda の上では
動かしていない。検査では、この crate を `tag` ではなく手元のソースで参照した。
router とログの設定、画面側の `main` は省いた。

## 画面側

`pdf` の feature は付けない (PDF を画面側で描かないため)。

```toml
worgue-thumbnail = { git = "https://github.com/worgue/worgue-thumbnail.git", tag = "0.1.1", features = ["s3"] }
aws-config = "1"
aws-sdk-lambda = "1"
aws-sdk-s3 = "1"
axum = "0.8"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "time"] }
tracing = "0.1"
```

fallback 画像 `fallback.jpg` は、下のコードのファイルと同じディレクトリに置く。

```rust
use std::sync::Arc;
use std::time::Duration;

use aws_config::SdkConfig;
use aws_sdk_lambda::error::DisplayErrorContext;
use aws_sdk_lambda::primitives::Blob;
use aws_sdk_lambda::types::InvocationType;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use worgue_thumbnail::{S3Store, Spec, Store, Thumbnail, Thumbnailer};

/// 段は決め打ちにする (URL などの外からの入力で受けない)
const PRESET: &str = "list";
/// サムネイルを待つ時間の上限。10 秒は出発点で、実測で決める
const WAIT: Duration = Duration::from_secs(10);
static FALLBACK: &[u8] = include_bytes!("fallback.jpg");

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone)]
pub struct App {
    lambda: aws_sdk_lambda::Client,
    function: String,
    thumbs: Arc<Thumbnailer<S3Store>>,
}

impl App {
    pub fn new(config: &SdkConfig, bucket: &str, function: &str) -> Self {
        // バケット・prefix・段は、サムネイル用 Lambda と同じにする (key を求めるのに使う)
        let store = S3Store::new(aws_sdk_s3::Client::new(config), bucket);
        let thumbs =
            Thumbnailer::new(store, "private/thumbs").preset(PRESET, Spec::inside(640, 640));
        Self {
            lambda: aws_sdk_lambda::Client::new(config),
            function: function.to_string(),
            thumbs: Arc::new(thumbs),
        }
    }
}

#[derive(serde::Serialize)]
struct Request<'a> {
    source_key: &'a str,
    preset: &'a str,
}

/// axum のハンドラから呼ぶ。`source_key` は、認証と閲覧の権限の確認を済ませてから、
/// アプリ側で決めて渡す。
pub async fn thumbnail(app: &App, source_key: &str) -> Response {
    // 保存先の読み取りも含めて、全体に時間切れを掛ける
    let error = match tokio::time::timeout(WAIT, load(app, source_key)).await {
        Ok(Ok(bytes)) => {
            let headers = [
                (CONTENT_TYPE, Thumbnail::CONTENT_TYPE),
                (CACHE_CONTROL, "private, max-age=3600"),
            ];
            return (headers, bytes).into_response();
        }
        Ok(Err(error)) => error,
        Err(_) => format!("{} 秒待っても終わりません", WAIT.as_secs()).into(),
    };
    tracing::warn!(source_key, %error, "サムネイルの代わりに fallback 画像を返します");
    let headers = [
        (CONTENT_TYPE, "image/jpeg"),
        // 長くキャッシュさせない (直った後に、早く本物へ切り替わるように)
        (CACHE_CONTROL, "private, max-age=60"),
    ];
    (headers, FALLBACK).into_response()
}

/// `get_or_create` は呼ばない (無いときに、画面側のプロセスで作ってしまう)。
async fn load(app: &App, source_key: &str) -> Result<Vec<u8>, Error> {
    let key = app.thumbs.key(source_key, PRESET, None)?;
    // 保存済みならそれを返す (表示のたびに Lambda を呼ばないため)
    if let Some(bytes) = read(app, &key).await? {
        return Ok(bytes);
    }

    let payload = serde_json::to_vec(&Request {
        source_key,
        preset: PRESET,
    })?;
    let output = app
        .lambda
        .invoke()
        .function_name(&app.function)
        .invocation_type(InvocationType::RequestResponse) // 同期 (終わるまで待つ)
        .payload(Blob::new(payload))
        .send()
        .await
        .map_err(|e| {
            let e = DisplayErrorContext(e);
            format!("サムネイル用 Lambda を呼べません: {e}")
        })?;
    // 関数が落ちても (メモリ超過・関数の時間切れを含む)、呼び出しは `Ok` になる。ここで見分ける
    if let Some(kind) = output.function_error() {
        return Err(format!("サムネイル用 Lambda がエラーで終わりました: {kind}").into());
    }

    read(app, &key)
        .await?
        .ok_or_else(|| "サムネイル用 Lambda は成功しましたが、保存先にありません".into())
}

async fn read(app: &App, key: &str) -> Result<Option<Vec<u8>>, Error> {
    app.thumbs.store().get(key).await.map_err(|e| {
        let e = DisplayErrorContext(&*e);
        format!("サムネイルの保存先を読めません: {e}").into()
    })
}
```

画面側から見える失敗は次のとおりで、どれも fallback になる。ログの文で見分けられる。

| 画面側で見える結果 | 主な原因 |
|---|---|
| 呼び出しが `Err` | 権限・関数名の誤り、同時実行数の上限、通信の失敗 |
| 呼び出しは `Ok` で、`function_error()` が `Some` | 関数が返したエラー (壊れた PDF など)、メモリ超過、関数の時間切れ |
| 画面側の時間切れ | 作成に時間が掛かっている (関数の時間切れより先に来ることがある) |
| 保存先を読めない | S3 の権限、通信の失敗 |
| 関数は成功したが、保存先に無い | 両側の設定の食い違い (下の「両側で揃えるもの」) |

`function_error()` を見ないと、関数が落ちたことに気づけない。

## サムネイル用 Lambda

コンテナイメージで動かし、[README の「PDF」](../README.md#pdf) の Dockerfile の例と同じフォントを入れてある前提。

```toml
worgue-thumbnail = { git = "https://github.com/worgue/worgue-thumbnail.git", tag = "0.1.1", features = ["s3", "pdf"] }
aws-config = "1"
aws-sdk-s3 = "1"
lambda_runtime = "1"
serde = { version = "1", features = ["derive"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use aws_config::BehaviorVersion;
use lambda_runtime::{run, service_fn, Error, LambdaEvent};
use worgue_thumbnail::{Limits, PdfFonts, S3Store, Spec, Thumbnailer};

#[derive(serde::Deserialize)]
struct Request {
    source_key: String,
    preset: String,
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    lambda_runtime::tracing::init_default_subscriber();

    // 起動時に 1 度だけ作り、呼び出しの間で使い回す
    let config = aws_config::load_defaults(BehaviorVersion::latest()).await;
    let store = S3Store::new(
        aws_sdk_s3::Client::new(&config),
        std::env::var("THUMBNAIL_BUCKET")?,
    );
    let fonts = PdfFonts::default()
        .sans("/usr/share/fonts/opentype/ipaexfont-gothic/ipaexg.ttf", 0)
        .serif("/usr/share/fonts/opentype/ipaexfont-mincho/ipaexm.ttf", 0);
    // バケット・prefix・段は、画面側と同じにする
    let thumbs = Thumbnailer::new(store, "private/thumbs")
        .preset("list", Spec::inside(640, 640))
        .pdf_fonts(fonts)
        .max_source_bytes(60 * 1024 * 1024)
        .limits(Limits {
            max_alloc: 80 * 1024 * 1024,
            ..Limits::default()
        });

    let thumbs = &thumbs;
    run(service_fn(move |event: LambdaEvent<Request>| async move {
        let Request { source_key, preset } = event.payload;
        // 作って保存するだけで、画像は応答に入れない (同期の応答には 6 MB の上限がある)
        thumbs.get_or_create(&source_key, &preset).await?;
        Ok::<(), Error>(())
    }))
    .await
}
```

作れなかった理由は、この関数のログに出る。画面側のログには、`function_error()` の値だけを残す。

## 注意点

- **画面側の時間切れは短くする**。10 秒を出発点に、実測で決める。画面側自身の実行期限と、上流
  (API Gateway など) の時間切れより短くして、fallback を返す余裕を残す
- **サムネイル用 Lambda にも時間切れを設定する**。画面側が待つのをやめても、関数は動き続ける
  (間に合わなかった分も、できあがれば保存され、次の表示で使われる)
- **fallback を長くキャッシュさせない**。例では 60 秒。長くすると、作れるようになった後も
  fallback が表示され続ける
- **失敗を記録する**。例は `tracing::warn!` で出すので、画面側で `tracing` の subscriber を設定しておく
  (設定が無いと、何も出力されない)
- **両側で揃えるもの**: バケット、prefix、段の名前と設定、この crate の版。違うと key が合わず、
  作れていても毎回 fallback になる
- **権限**: 画面側は、サムネイル用 Lambda の `lambda:InvokeFunction` と、サムネイルの読み取り
  (`s3:GetObject`)。サムネイル用 Lambda は、元画像の読み取り (`s3:GetObject`) と、サムネイルの
  読み書き (`s3:GetObject` / `s3:PutObject`)。両側に、バケットの `s3:ListBucket` も要る
  (無いと、保存済みが無いときに S3 が 403 を返す)

## ブラウザで差し替える場合

ブラウザがサムネイルの URL を直接読む構成なら、画像の取得に失敗したときの差し替えは、`<img>` の
`onerror` でもよい。

```html
<img src="<サムネイルの URL>" alt="" onerror="this.onerror=null; this.src='/static/fallback.jpg'">
```

`this.onerror=null` は、fallback 画像も読めないときに差し替えを繰り返さないため。代わりになるのは
画像の差し替えだけで、PDF の処理を画面の応答から分けることは変わらない。画面側が fallback を 200 で
返す上の例では、`onerror` は動かない。
