use sha2::{Digest, Sha256};

/// 加工の内容が変わる変更をしたら上げる (保存済みのサムネイルを読まなくなる)。
const RENDER_VERSION: u32 = 1;

/// 枠への合わせ方。どちらも元の画像より大きくはしない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// 縦横比を保って枠の中に収める (sorl の `"640x640"`)
    Inside,
    /// 枠の縦横比に合わせて中央を切り抜く (sorl の `crop="center"`)
    Cover,
}

/// サムネイルの 1 つの段の設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub width: u32,
    pub height: u32,
    pub fit: Fit,
    /// JPEG の品質 (1〜100)
    pub quality: u8,
}

impl Spec {
    pub const DEFAULT_QUALITY: u8 = 80;

    /// 縦横比を保って `width` x `height` の中に収める。
    pub const fn inside(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            fit: Fit::Inside,
            quality: Self::DEFAULT_QUALITY,
        }
    }

    /// 中央を切り抜いて `width` x `height` にする。
    pub const fn cover(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            fit: Fit::Cover,
            quality: Self::DEFAULT_QUALITY,
        }
    }

    pub const fn quality(mut self, quality: u8) -> Self {
        self.quality = quality;
        self
    }

    /// 設定のハッシュ (保存先のファイル名に入れる)。設定を変えると別の名前になる。
    pub(crate) fn digest(&self) -> String {
        let fit = match self.fit {
            Fit::Inside => "inside",
            Fit::Cover => "cover",
        };
        short_hash(&format!(
            "v{RENDER_VERSION}:{}x{}:{fit}:q{}",
            self.width, self.height, self.quality
        ))
    }
}

/// 加工の前に切り抜く範囲。値は画像の幅・高さに対する比率 (0〜1)。
/// 回転を補正した後の向きで数える。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl Region {
    pub(crate) fn digest(&self) -> String {
        short_hash(&format!(
            "{:.6}:{:.6}:{:.6}:{:.6}",
            self.left, self.top, self.width, self.height
        ))
    }
}

pub(crate) fn short_hash(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes())[..6])
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 設定が変わるとハッシュが変わる() {
        let base = Spec::inside(640, 640);
        assert_eq!(base.digest(), Spec::inside(640, 640).digest());
        assert_ne!(base.digest(), Spec::inside(641, 640).digest());
        assert_ne!(base.digest(), Spec::cover(640, 640).digest());
        assert_ne!(base.digest(), base.quality(70).digest());
        assert_eq!(base.digest().len(), 12);
    }
}
