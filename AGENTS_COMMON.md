# AGENTS_COMMON.md

このリポジトリで作業する coding agent (Claude Code / Codex 等) 共通の指示書です。
agent 非依存の指示はすべてここに書きます (Claude / Codex 固有の記述のみ CLAUDE.md / CODEX.md)。

## 言語設定

**このプロジェクトは日本語が基準です。エージェントとのやり取りは日本語で行ってください。**
コメント、ドキュメント、コミットメッセージなど、すべて日本語で記述してください。
コミットメッセージは gitmoji + 日本語で書く: `:{gitmoji}: {日本語の要約}` (例: `:sparkles: 〜を追加` / `:bug: 〜を修正` / `:memo: 〜を追記`)

## ファイルフォーマット

- 文字エンコーディング: UTF-8
- すべてのファイルは改行（LF）で終わる
- 行末の空白は削除する

## 開発

- **ビルドを伴う cargo (`build` / `test` / `clippy` / `check` / `run`) は just のレシピ経由で回し、
  素の `cargo` を撃たない**。レシピは `scripts/vm-cargo.sh` 経由で cargo を呼び、開発用の VM の中では
  1 本ずつ、メモリと実行時間の上限の中で走らせる。`[vm-cargo] 別の cargo の完了を待っています` と
  出たら、止めずに待つ。専用のレシピに無い実行は `just cargo <引数>`。
  `cargo fmt` / `cargo tree` などビルドを伴わないものは素でよい
- 編集後は `just fmt` / `just lint` / `just test` を通す。CI (`.github/workflows/test.yml`) も
  同じレシピを使う。重い検査は commit 時の hook に入れない
- 外部 I/O は `Store` trait で切り、テストは `MemoryStore` で回す
- AWS は dev のアカウントだけを持ち、普段のテストでは使わない。確認のために一時的に作る
  リソースは、名前を `worgue-thumbnail-check-<用途>` で始め、終わったら消す (消すのはこの一時的な
  ものだけ)
- 依存の crate のコンパイル結果は、CI (`.github/workflows/build-cache.yml`) が作り、開発用の VM の
  ビルドが読む
  - justfile に cargo の新しい形を足したら、`scripts/build-cache-commands.txt` にも足す
  - 依存か `rust-toolchain.toml` の版を変えて `dev` へ push した後は、`build-cache` の run の完了を
    待ってから VM でビルドする
  - `build-cache.yml` と `scripts/build-cache-build.sh` は配布元の写しなので、このリポジトリで編集しない
- 変更を入れたら `CHANGELOG.md` の `[Unreleased]` に書く。加工の結果が変わる変更では
  `src/spec.rs` の `RENDER_VERSION` を上げる

## リリース

- 準備は agent が `dev` で行う: `Cargo.toml` の version → `Cargo.lock` に反映 → `CHANGELOG.md` の
  `[Unreleased]` の中身を `## [X.Y.Z]` の節へ移す → 検査 → `:bookmark: X.Y.Z リリース` で commit →
  `dev` へ push → CI が green
- `main` と tag は agent が push しない。人が `just ship-prod` で main を進め、tag を打つ
  (tag の push で `.github/workflows/release.yml` が GitHub Release を作る)

## secret の取り扱い

- env ファイル (`.envrc*` 等) を `cat` / `sed` / `grep` 等で画面に表示しない。存在の確認は、
  値を出さない有無の判定で行う
- API キーなどの secret は AWS SSM Parameter Store に `SecureString` で置く
  (`aws ssm put-parameter --type SecureString` / `aws ssm get-parameter --with-decryption`)

## 公開リポジトリとしての規律

コード・コメント・テストデータ・文書・コミットメッセージに、次のものを書かない:

- 組織の内部の固有名詞 (他のプロジェクト名・顧客名・案件名) と、内部の文書への参照
- 課題の管理番号、クラウドのアカウント ID、エンドポイント、secret

`.gitignore` に入っているローカルの設定と作業コピーは commit しない。`forge.local.toml` は
git に入らないので、新しい開発環境では置き直す。
