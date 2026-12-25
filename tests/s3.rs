//! `S3Store` を実際の S3 で確かめる。`#[ignore]` なので、通常のテストと CI では動かない。
//! 空の bucket を用意し、`S3_CHECK_BUCKET=<bucket> just test --test s3 -- --ignored` で回す。
//! 認証情報は環境変数 (`AWS_REGION` / `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY`、
//! あれば `AWS_SESSION_TOKEN`) から読む。途中で落ちると、置いた object が残る。
#![cfg(feature = "s3")]

use std::future::Future;

use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use aws_sdk_s3::error::ProvideErrorMetadata;
use aws_sdk_s3::operation::get_object::GetObjectError;
use aws_sdk_s3::{Client, Config};
use tokio::task::JoinSet;
use worgue_thumbnail::{Limited, S3Store, Store, StoreError};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("環境変数 {name} が要る"))
}

fn client() -> Client {
    let credentials = Credentials::new(
        env("AWS_ACCESS_KEY_ID"),
        env("AWS_SECRET_ACCESS_KEY"),
        std::env::var("AWS_SESSION_TOKEN").ok(),
        None,
        "env",
    );
    let config = Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new(env("AWS_REGION")))
        .credentials_provider(credentials)
        .build();
    Client::from_conf(config)
}

/// 全部の key に、50 件ずつ並行に `op` を行う。
async fn for_each_key<F, Fut>(store: &S3Store, keys: &[String], op: F)
where
    F: Fn(S3Store, String) -> Fut,
    Fut: Future<Output = Result<(), StoreError>> + Send + 'static,
{
    for chunk in keys.chunks(50) {
        let mut tasks = JoinSet::new();
        for key in chunk {
            tasks.spawn(op(store.clone(), key.clone()));
        }
        while let Some(done) = tasks.join_next().await {
            done.unwrap().unwrap();
        }
    }
}

async fn sorted_list(store: &S3Store, prefix: &str) -> Vec<String> {
    let mut keys = store.list(prefix).await.unwrap();
    keys.sort();
    keys
}

#[tokio::test]
#[ignore = "実際の S3 の空の bucket が要る"]
async fn 実際の_s3_で各操作を確かめる() {
    let bucket = env("S3_CHECK_BUCKET");
    let client = client();
    let store = S3Store::new(client.clone(), &bucket);

    // 使っている bucket を壊さないよう、空でなければ何も書かずに落ちる
    assert!(
        store.list("").await.unwrap().is_empty(),
        "bucket が空でない"
    );

    // 無い key
    assert_eq!(store.get("none").await.unwrap(), None);
    assert_eq!(
        store.get_limited("none", 10).await.unwrap(),
        Limited::NotFound
    );
    assert!(!store.exists("none").await.unwrap());
    store.delete("none").await.unwrap();

    // 3 MiB の本文 (4 バイトごとに違う値)
    let body: Vec<u8> = (0..3 * 1024 * 1024 / 4u32)
        .flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    let size = body.len() as u64;
    let large = "large.bin";
    store.put(large, body.clone(), "image/png").await.unwrap();
    // assert_eq! だと、落ちたときに本文の全部を出す
    assert!(store.get(large).await.unwrap().as_ref() == Some(&body));
    assert!(store.exists(large).await.unwrap());
    let head = client
        .head_object()
        .bucket(&bucket)
        .key(large)
        .send()
        .await
        .unwrap();
    assert_eq!(head.content_type(), Some("image/png"));
    assert!(store.get_limited(large, size).await.unwrap() == Limited::Found(body));
    assert!(store.get_limited(large, size - 1).await.unwrap() == Limited::TooLarge);
    store
        .put(large, b"new".to_vec(), "image/jpeg")
        .await
        .unwrap();
    assert_eq!(store.get(large).await.unwrap(), Some(b"new".to_vec()));

    // エスケープが要る key
    let odd = "記号/日本語 a+b%20c.jpg";
    store.put(odd, b"odd".to_vec(), "image/jpeg").await.unwrap();
    assert_eq!(store.get(odd).await.unwrap(), Some(b"odd".to_vec()));
    assert!(store.exists(odd).await.unwrap());
    assert_eq!(store.list("記号/日本語 a+").await.unwrap(), [odd]);
    store.delete(odd).await.unwrap();
    assert!(!store.exists(odd).await.unwrap());

    // 1 ページ (1000 件) を超える一覧。名前の始まりが似た、prefix の外の key は入らない
    let many: Vec<String> = (0..1001).map(|i| format!("many/{i:04}")).collect();
    let outside = "many2/x".to_string();
    let put = |store: S3Store, key: String| async move {
        store.put(&key, b"x".to_vec(), "text/plain").await
    };
    for_each_key(&store, &many, put).await;
    for_each_key(&store, std::slice::from_ref(&outside), put).await;
    assert_eq!(sorted_list(&store, "many/").await, many);
    assert!(store.list("nothing/").await.unwrap().is_empty());

    // bucket が無いのは「key が無い」とは違い、エラーになる
    let missing = S3Store::new(client, format!("{bucket}-none"));
    let error = missing.get("none").await.unwrap_err();
    let code = error
        .downcast_ref::<GetObjectError>()
        .and_then(|e| e.code());
    assert_eq!(code, Some("NoSuchBucket"));

    // 置いた object を全部消す
    let mut placed = many;
    placed.extend([outside, large.to_string()]);
    for_each_key(&store, &placed, |store, key| async move {
        store.delete(&key).await
    })
    .await;
    assert!(!store.exists(large).await.unwrap());
    assert!(!store.exists(&placed[0]).await.unwrap());
    assert!(store.list("").await.unwrap().is_empty());
}
