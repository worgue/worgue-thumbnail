use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};

#[cfg(feature = "pdf")]
use crate::pdf::{is_pdf, render_pdf, PdfFonts};
use crate::render::{render, too_large, Limits};
use crate::spec::hex;
use crate::{Error, Limited, Region, Spec, Store};

const CONTENT_TYPE: &str = "image/jpeg";

/// 取り出したサムネイル。
#[derive(Debug, Clone)]
pub struct Thumbnail {
    pub bytes: Vec<u8>,
    /// 保存先の key
    pub key: String,
    /// 中身から作った ETag (引用符つき)
    pub etag: String,
    /// 今回作った (保存済みを読んだのではない)
    pub created: bool,
}

impl Thumbnail {
    pub const CONTENT_TYPE: &'static str = CONTENT_TYPE;

    fn new(key: String, bytes: Vec<u8>, created: bool) -> Self {
        let etag = format!("\"{}\"", hex(&Sha256::digest(&bytes)[..16]));
        Self {
            bytes,
            key,
            etag,
            created,
        }
    }
}

/// [`Thumbnailer::warm`] の結果。
#[derive(Debug, Default)]
pub struct WarmReport {
    /// 新しく作った数
    pub created: usize,
    /// 保存済みだった数
    pub existing: usize,
    /// 失敗した元画像の key と理由
    pub failed: Vec<(String, String)>,
}

/// [`Thumbnailer::cleanup`] の結果。
#[derive(Debug, Default)]
pub struct CleanupReport {
    /// 残した数
    pub kept: usize,
    /// 元画像が無くなっていたもの
    pub orphaned: Vec<String>,
    /// 今の段の設定に合わないもの (段を消した・設定を変えた)
    pub stale: Vec<String>,
}

/// 段の定義と保存先を持ち、サムネイルを取り出す。
#[derive(Debug)]
pub struct Thumbnailer<S> {
    store: S,
    prefix: String,
    presets: BTreeMap<String, Spec>,
    limits: Limits,
    max_source_bytes: Option<u64>,
    #[cfg(feature = "pdf")]
    pdf_fonts: PdfFonts,
}

impl<S: Store> Thumbnailer<S> {
    /// `prefix` はサムネイルを置く場所 (例: `private/thumbs`)。元画像の置き場所と重ねない。
    pub fn new(store: S, prefix: &str) -> Self {
        Self {
            store,
            prefix: prefix.trim_matches('/').to_string(),
            presets: BTreeMap::new(),
            limits: Limits::default(),
            max_source_bytes: None,
            #[cfg(feature = "pdf")]
            pdf_fonts: PdfFonts::default(),
        }
    }

    /// 段を足す。名前は key と URL に入るので、英数字と `-` `_` だけにする。
    pub fn preset(mut self, name: &str, spec: Spec) -> Self {
        assert!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "段の名前に使えるのは英数字と - _ だけです: {name:?}"
        );
        self.presets.insert(name.to_string(), spec);
        self
    }

    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// 元画像の大きさの上限 (バイト)。超えるものは、全部を読む前に [`Error::Image`] で断る。
    /// 設定しなければ、大きさでは断らない。
    ///
    /// 保存先には [`Store::get_limited`] の実装が要る (`S3Store` と `MemoryStore` にはある)。
    pub fn max_source_bytes(mut self, max: u64) -> Self {
        self.max_source_bytes = Some(max);
        self
    }

    /// 日本語などのフォントが埋め込まれていない PDF に使う、代わりのフォント。
    #[cfg(feature = "pdf")]
    pub fn pdf_fonts(mut self, fonts: PdfFonts) -> Self {
        self.pdf_fonts = fonts;
        self
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn preset_names(&self) -> impl Iterator<Item = &str> {
        self.presets.keys().map(String::as_str)
    }

    fn spec(&self, preset: &str) -> Result<&Spec, Error> {
        self.presets
            .get(preset)
            .ok_or_else(|| Error::UnknownPreset(preset.to_string()))
    }

    /// その元画像のサムネイルを置く場所 (末尾は `/`)。
    fn source_prefix(&self, source_key: &str) -> String {
        format!("{}/{}/", self.prefix, source_key.trim_start_matches('/'))
    }

    /// サムネイルの保存先の key。
    pub fn key(
        &self,
        source_key: &str,
        preset: &str,
        region: Option<&Region>,
    ) -> Result<String, Error> {
        let spec = self.spec(preset)?;
        let region = region
            .map(|r| format!("-r{}", r.digest()))
            .unwrap_or_default();
        Ok(format!(
            "{}{preset}-{}{region}.jpg",
            self.source_prefix(source_key),
            spec.digest()
        ))
    }

    /// サムネイルを取り出す。保存済みが無ければ、元画像から作って保存する。
    pub async fn get_or_create(&self, source_key: &str, preset: &str) -> Result<Thumbnail, Error> {
        self.fetch(source_key, preset, None).await
    }

    /// 元画像の一部 (`region`) を切り抜いたサムネイルを取り出す。
    pub async fn get_or_create_region(
        &self,
        source_key: &str,
        preset: &str,
        region: Region,
    ) -> Result<Thumbnail, Error> {
        self.fetch(source_key, preset, Some(region)).await
    }

    async fn fetch(
        &self,
        source_key: &str,
        preset: &str,
        region: Option<Region>,
    ) -> Result<Thumbnail, Error> {
        let spec = *self.spec(preset)?;
        let key = self.key(source_key, preset, region.as_ref())?;
        if let Some(bytes) = self.store.get(&key).await.map_err(Error::Store)? {
            return Ok(Thumbnail::new(key, bytes, false));
        }
        let source = self.source(source_key).await?;
        let limits = self.limits;
        #[cfg(feature = "pdf")]
        let fonts = self.pdf_fonts.clone();
        // 加工は CPU を使い切るので、非同期のスレッドを止めないよう別のスレッドで行う。
        // 終わるまで待つ (投げっぱなしにしない)
        let bytes = tokio::task::spawn_blocking(move || {
            #[cfg(feature = "pdf")]
            if is_pdf(&source) {
                return render_pdf(source, &spec, region.as_ref(), &limits, &fonts);
            }
            render(&source, &spec, region.as_ref(), &limits)
        })
        .await??;
        // 同時に同じものを作っても、同じ key に同じ内容を書くだけ
        self.store
            .put(&key, bytes.clone(), CONTENT_TYPE)
            .await
            .map_err(Error::Store)?;
        Ok(Thumbnail::new(key, bytes, true))
    }

    async fn source(&self, key: &str) -> Result<Vec<u8>, Error> {
        let found = match self.max_source_bytes {
            None => self.store.get(key).await.map_err(Error::Store)?,
            Some(max) => match self
                .store
                .get_limited(key, max)
                .await
                .map_err(Error::Store)?
            {
                Limited::Found(bytes) => Some(bytes),
                Limited::NotFound => None,
                Limited::TooLarge => return Err(too_large()),
            },
        };
        found.ok_or_else(|| Error::SourceNotFound(key.to_string()))
    }

    /// 元画像 1 つのサムネイルを全部消す。元画像を差し替え・削除するときに呼ぶ。
    pub async fn purge(&self, source_key: &str) -> Result<usize, Error> {
        let keys = self
            .store
            .list(&self.source_prefix(source_key))
            .await
            .map_err(Error::Store)?;
        for key in &keys {
            self.store.delete(key).await.map_err(Error::Store)?;
        }
        Ok(keys.len())
    }

    /// 元画像の一覧について、全部の段のサムネイルを作っておく (既存の画像への後付け)。
    /// 1 つ失敗しても止めず、結果に記録する。
    pub async fn warm<I, K>(&self, source_keys: I) -> Result<WarmReport, Error>
    where
        I: IntoIterator<Item = K>,
        K: AsRef<str>,
    {
        let mut report = WarmReport::default();
        for source_key in source_keys {
            let source_key = source_key.as_ref();
            for preset in self.presets.keys() {
                match self.get_or_create(source_key, preset).await {
                    Ok(t) if t.created => report.created += 1,
                    Ok(_) => report.existing += 1,
                    Err(e) => report.failed.push((source_key.to_string(), e.to_string())),
                }
            }
        }
        Ok(report)
    }

    /// 要らなくなったサムネイルを探す。`delete` が true なら消す (false は確認だけ)。
    ///
    /// 対象は、元画像が無くなったものと、今の段の設定に合わないもの。
    pub async fn cleanup(&self, delete: bool) -> Result<CleanupReport, Error> {
        let root = format!("{}/", self.prefix);
        let current: BTreeSet<String> = self
            .presets
            .iter()
            .map(|(name, spec)| format!("{name}-{}", spec.digest()))
            .collect();
        let mut report = CleanupReport::default();
        let mut source_exists: BTreeMap<String, bool> = BTreeMap::new();
        for key in self.store.list(&root).await.map_err(Error::Store)? {
            let Some((source_key, file)) = key[root.len()..].rsplit_once('/') else {
                continue;
            };
            let stem = file.strip_suffix(".jpg").unwrap_or(file);
            // 切り抜きの分は `<段>-<設定>-r<枠>`
            let stem = stem.split_once("-r").map_or(stem, |(head, _)| head);
            if !current.contains(stem) {
                report.stale.push(key);
                continue;
            }
            let exists = match source_exists.get(source_key) {
                Some(exists) => *exists,
                None => {
                    let exists = self.store.exists(source_key).await.map_err(Error::Store)?;
                    source_exists.insert(source_key.to_string(), exists);
                    exists
                }
            };
            if exists {
                report.kept += 1;
            } else {
                report.orphaned.push(key);
            }
        }
        if delete {
            for key in report.orphaned.iter().chain(&report.stale) {
                self.store.delete(key).await.map_err(Error::Store)?;
            }
        }
        Ok(report)
    }
}
