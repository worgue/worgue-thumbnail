use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Mutex;

pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

/// 元画像とサムネイルの保存先。S3 の実装は feature `s3` の `S3Store`。
pub trait Store: Send + Sync {
    /// key の中身。無ければ `None` (エラーにしない)。
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StoreError>> + Send;

    fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    fn exists(&self, key: &str) -> impl Future<Output = Result<bool, StoreError>> + Send;

    /// prefix で始まる key の一覧。
    fn list(&self, prefix: &str) -> impl Future<Output = Result<Vec<String>, StoreError>> + Send;

    /// 無い key を消してもエラーにしない。
    fn delete(&self, key: &str) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// 大きさが `max_bytes` 以下のときだけ中身を返す。超えるときは、全部を読む前に
    /// [`Limited::TooLarge`] を返す。
    ///
    /// [`Thumbnailer::max_source_bytes`](crate::Thumbnailer::max_source_bytes) を設定したときだけ
    /// 呼ばれる。既定の実装は、上限が効いていないまま読むことが無いように、何も読まずに
    /// エラーを返す。自作の保存先で上限を使うときは実装する。
    fn get_limited(
        &self,
        key: &str,
        max_bytes: u64,
    ) -> impl Future<Output = Result<Limited, StoreError>> + Send {
        let _ = (key, max_bytes);
        async {
            Err("この保存先は、大きさの上限つきの取得 (get_limited) に対応していません".into())
        }
    }
}

/// [`Store::get_limited`] の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Limited {
    Found(Vec<u8>),
    NotFound,
    /// 上限を超えている (中身は全部を読んでいない)
    TooLarge,
}

/// メモリ上の保存先 (テスト用)。
#[derive(Debug, Default)]
pub struct MemoryStore {
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl MemoryStore {
    pub fn insert(&self, key: &str, bytes: Vec<u8>) {
        self.lock().insert(key.to_string(), bytes);
    }

    pub fn keys(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>> {
        self.objects.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Store for MemoryStore {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.lock().get(key).cloned())
    }

    async fn put(&self, key: &str, bytes: Vec<u8>, _content_type: &str) -> Result<(), StoreError> {
        self.insert(key, bytes);
        Ok(())
    }

    async fn exists(&self, key: &str) -> Result<bool, StoreError> {
        Ok(self.lock().contains_key(key))
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        Ok(self
            .lock()
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect())
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        self.lock().remove(key);
        Ok(())
    }

    async fn get_limited(&self, key: &str, max_bytes: u64) -> Result<Limited, StoreError> {
        Ok(match self.lock().get(key) {
            None => Limited::NotFound,
            Some(bytes) if bytes.len() as u64 > max_bytes => Limited::TooLarge,
            Some(bytes) => Limited::Found(bytes.clone()),
        })
    }
}
