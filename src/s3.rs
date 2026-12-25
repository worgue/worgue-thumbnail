use aws_sdk_s3::operation::get_object::GetObjectOutput;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::Client;

use crate::store::{Limited, Store, StoreError};

/// S3 のバケット 1 つを保存先にする。
///
/// 無い key を読んだときに「無い」と分かるには `s3:ListBucket` の権限が要る
/// (無いと S3 は 404 ではなく 403 を返し、エラーになる)。
#[derive(Debug, Clone)]
pub struct S3Store {
    client: Client,
    bucket: String,
}

impl S3Store {
    pub fn new(client: Client, bucket: impl Into<String>) -> Self {
        Self {
            client,
            bucket: bucket.into(),
        }
    }

    /// 応答の本文は、まだ読んでいない。無い key は `None`。
    async fn open(&self, key: &str) -> Result<Option<GetObjectOutput>, StoreError> {
        let sent = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await;
        match sent {
            Ok(out) => Ok(Some(out)),
            Err(e) => {
                let e = e.into_service_error();
                if e.is_no_such_key() {
                    Ok(None)
                } else {
                    Err(e.into())
                }
            }
        }
    }
}

/// 本文を `max_bytes` まで読む。`content_length` が上限を超えていれば、本文を読まない。
/// 長さの情報が無い・実際と違うときのために、読みながらも数える。
async fn read_limited(
    mut body: ByteStream,
    content_length: Option<i64>,
    max_bytes: u64,
) -> Result<Limited, StoreError> {
    let length = content_length.and_then(|n| u64::try_from(n).ok());
    if length.is_some_and(|n| n > max_bytes) {
        return Ok(Limited::TooLarge);
    }
    let mut bytes = Vec::with_capacity(length.and_then(|n| n.try_into().ok()).unwrap_or(0));
    while let Some(chunk) = body.try_next().await? {
        if (bytes.len() + chunk.len()) as u64 > max_bytes {
            return Ok(Limited::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Limited::Found(bytes))
}

impl Store for S3Store {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        match self.open(key).await? {
            Some(out) => Ok(Some(out.body.collect().await?.into_bytes().to_vec())),
            None => Ok(None),
        }
    }

    async fn get_limited(&self, key: &str, max_bytes: u64) -> Result<Limited, StoreError> {
        match self.open(key).await? {
            Some(out) => read_limited(out.body, out.content_length, max_bytes).await,
            None => Ok(Limited::NotFound),
        }
    }

    async fn put(&self, key: &str, bytes: Vec<u8>, content_type: &str) -> Result<(), StoreError> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_type(content_type)
            .body(ByteStream::from(bytes))
            .send()
            .await?;
        Ok(())
    }

    async fn exists(&self, key: &str) -> Result<bool, StoreError> {
        let sent = self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await;
        match sent {
            Ok(_) => Ok(true),
            Err(e) => {
                let e = e.into_service_error();
                if e.is_not_found() {
                    Ok(false)
                } else {
                    Err(e.into())
                }
            }
        }
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        let mut keys = Vec::new();
        let mut pages = self
            .client
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix(prefix)
            .into_paginator()
            .send();
        while let Some(page) = pages.next().await {
            keys.extend(
                page?
                    .contents()
                    .iter()
                    .filter_map(|o| o.key().map(String::from)),
            );
        }
        Ok(keys)
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use super::*;

    async fn read(content_length: Option<i64>, max_bytes: u64) -> Limited {
        read_limited(ByteStream::from(vec![7; 100]), content_length, max_bytes)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn 上限つきで本文を読む() {
        let found = Limited::Found(vec![7; 100]);
        // 長さの情報が、ある・無い・実際より小さい
        for length in [Some(100), None, Some(10), Some(-1)] {
            assert_eq!(read(length, 100).await, found, "{length:?}");
            assert_eq!(read(length, 99).await, Limited::TooLarge, "{length:?}");
        }
    }

    /// 10 バイトずつ渡し、`left` 回を超えて読まれたら落ちる本文。
    struct Chunks {
        left: usize,
    }

    impl http_body::Body for Chunks {
        type Data = bytes::Bytes;
        type Error = StoreError;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<http_body::Frame<bytes::Bytes>, StoreError>>> {
            self.left = self.left.checked_sub(1).expect("上限を超えた後も読んだ");
            let chunk = bytes::Bytes::from_static(&[7; 10]);
            Poll::Ready(Some(Ok(http_body::Frame::data(chunk))))
        }
    }

    #[tokio::test]
    async fn 上限を超えたら本文の続きを読まない() {
        // 25 バイトまでなので、3 つ目で分かる。長さの情報が大きければ 1 つも読まない
        for (content_length, left) in [(None, 3), (Some(5), 3), (Some(1000), 0)] {
            let body = ByteStream::from_body_1_x(Chunks { left });
            let read = read_limited(body, content_length, 25).await.unwrap();
            assert_eq!(read, Limited::TooLarge, "{content_length:?}");
        }
    }
}
