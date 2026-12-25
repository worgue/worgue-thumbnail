use crate::store::StoreError;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 定義されていない段の名前
    #[error("サムネイルの段 `{0}` は定義されていません")]
    UnknownPreset(String),
    /// 元画像が保存先に無い
    #[error("元の画像 `{0}` がありません")]
    SourceNotFound(String),
    /// 元画像を読めない (壊れている、対応していない形式、大きすぎる)
    #[error("画像を読めません: {0}")]
    Image(#[from] image::ImageError),
    /// 切り抜きの枠が画像の外、または大きさが 0
    #[error("切り抜きの枠が正しくありません")]
    InvalidRegion,
    /// 保存先の読み書きの失敗
    #[error("保存先の読み書きに失敗しました: {0}")]
    Store(#[source] StoreError),
    /// 加工のタスクが落ちた
    #[error("画像の加工が中断しました: {0}")]
    Join(#[from] tokio::task::JoinError),
}
