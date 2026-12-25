# 引数にスペースが含まれても分解されないよう位置パラメータを有効化する
# (例: just test -- --exact "a b")。pass-through するレシピの body では "$@" を使う
set positional-arguments

# cargo は scripts/vm-cargo.sh を通す (VM の中では 1 本ずつ、メモリの上限と実行時間の上限つき)
cargo := justfile_directory() / "scripts/vm-cargo.sh"

# semgrep の版 (ローカルと CI で共用。上げたら just semgrep-all を一度回す)
semgrep_version := "1.190.0"

# デフォルトレシピ: レシピ一覧を表示
default:
    @just --list

# --- 開発環境 ---

# 開発環境の用意 (作り直した後もこれ 1 回で揃う)。2 回目からは、足りないものだけを入れる
install: install-tools
    pre-commit install && pre-commit install-hooks
    cargo fetch --locked

# home に入る CLI。未導入か、版が違うときだけ入れる
install-tools:
    #!/usr/bin/env bash
    set -euo pipefail
    command -v pre-commit >/dev/null || uv tool install pre-commit
    # 版は CI (test.yml) に揃える
    gitleaks_ver="$(sed -n 's/^ *GITLEAKS_VERSION: "\([0-9.]*\)".*/\1/p' .github/workflows/test.yml | sed -n '1p')"
    [ -n "$gitleaks_ver" ] || { echo "test.yml から gitleaks の版を読めません" >&2; exit 1; }
    if [ "$(gitleaks version 2>/dev/null)" != "$gitleaks_ver" ]; then
        just install-gitleaks "$gitleaks_ver"
    fi

# gitleaks を ~/.local/bin に入れる (install-tools が版を渡して呼ぶ)。Release の checksums.txt と照合する
install-gitleaks version:
    #!/usr/bin/env bash
    set -euo pipefail
    case "$(uname -m)" in aarch64|arm64) a=arm64;; x86_64) a=x64;; *) echo "対応していない CPU です: $(uname -m)" >&2; exit 1;; esac
    case "$(uname -s)" in Linux) o=linux;; Darwin) o=darwin;; *) echo "対応していない OS です: $(uname -s)" >&2; exit 1;; esac
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    base="https://github.com/gitleaks/gitleaks/releases/download/v{{version}}"
    tgz="gitleaks_{{version}}_${o}_${a}.tar.gz"
    curl -sSfL -o "$tmp/$tgz" "$base/$tgz"
    curl -sSfL -o "$tmp/checksums.txt" "$base/gitleaks_{{version}}_checksums.txt"
    (cd "$tmp" && grep -F "  $tgz" checksums.txt | shasum -a 256 -c -)
    tar -xzf "$tmp/$tgz" -C "$tmp" gitleaks
    mkdir -p ~/.local/bin
    install -m 755 "$tmp/gitleaks" ~/.local/bin/gitleaks

# --- ビルド・検査 ---

# ビルド (全部の feature)
build: _target-gc-guard
    {{cargo}} build --all-features --locked

# テスト実行 (引数は cargo test にパススルー)
test *args: _target-gc-guard
    {{cargo}} test --all-features --locked "$@"

# リンター実行 (warning もエラー扱い)
lint: _target-gc-guard
    {{cargo}} clippy --all-targets --all-features --locked -- -D warnings

# フォーマッター実行
fmt:
    cargo fmt --all

# フォーマットの確認だけ
fmt-check:
    cargo fmt --all -- --check

# SAST。CI が push ごとに全量で回す。registry のルールは実行時に取得する (内容は固定しない)
semgrep-all:
    uvx semgrep@{{semgrep_version}} scan --config p/rust --error --strict --metrics=off .

# 任意の cargo を、上限つきの script 経由で実行する (例: just cargo build --features s3)
cargo *args: _target-gc-guard
    {{cargo}} "$@"

# --- 昇格・リリース ---

# prod 昇格 = リリース (人が main の worktree で実行する)。
# origin/dev 先端 (sha 省略時) の CI を検証 → main を ff → 版の tag を push → Release を確認。
# 表示だけ見るなら DRY_RUN=1 just ship-prod
ship-prod sha="":
    bash scripts/ship.sh prod {{sha}}

# --- target/ の GC ---

# target/ を作り直し、フルビルド直後のサイズを baseline として記録する
target-gc:
    #!/usr/bin/env bash
    set -uo pipefail
    state=".forge/vm/target-gc"
    mkdir -p "$(dirname "$state")"
    now=$(date +%s)
    echo "[target-gc] cargo clean → フルビルドで baseline を取り直します (数分かかります)"
    # clean も script を通す (素の cargo clean は、実行中のビルドを待たずに target/ を消す)
    if ! {{cargo}} clean; then
        echo "[target-gc] cargo clean に失敗したため中止します (baseline は更新していません)" >&2
        exit 1
    fi
    # VM_CARGO_REPORT=1 で、script がメモリの上限と scope の最大メモリを出す。target/ を測れない (別の target-gc の clean と重なった) ときも、baseline を更新しない
    if VM_CARGO_REPORT=1 {{cargo}} build --all-targets --all-features \
        && kb=$(du -sk target 2>/dev/null | cut -f1) && [ "${kb:-0}" -gt 0 ]; then
        printf 'baseline_kb=%s\nlast_gc=%s\nlast_check=%s\n' "$kb" "$now" "$now" > "$state"
        echo "[target-gc] baseline = $((kb / 1024)) MiB を記録しました (フルビルド $(( $(date +%s) - now )) 秒)"
    else
        # 編集途中の壊れたツリー・上限 (メモリ / 実行時間) で止まった場合に、失敗ビルドの
        # 途中サイズを baseline として過小記録しない (gc 時刻だけ更新して次回に回す)
        base=$(sed -n 's/^baseline_kb=//p' "$state" 2>/dev/null | tail -1)
        printf 'baseline_kb=%s\nlast_gc=%s\nlast_check=%s\n' "${base:-0}" "$now" "$now" > "$state"
        echo "[target-gc] ビルド失敗 (または target/ を測れない) のため baseline は更新していません ($(( $(date +%s) - now )) 秒で終了)" >&2
        exit 1
    fi

# cargo を呼ぶレシピの前段ガード。TARGET_GC=never で無効化、TARGET_GC_RATIO で倍率変更。
# CI (GitHub Actions は CI=true) では発火させない
_target-gc-guard:
    #!/usr/bin/env bash
    set -uo pipefail
    [ "${TARGET_GC:-}" = "never" ] && exit 0
    [ -n "${CI:-}" ] && exit 0
    state=".forge/vm/target-gc"
    now=$(date +%s)
    if [ ! -f "$state" ]; then
        echo "[target-gc] baseline 未確立のため target-gc を実行します"
        exec just target-gc
    fi
    baseline_kb=$(sed -n 's/^baseline_kb=//p' "$state" | tail -1)
    last_gc=$(sed -n 's/^last_gc=//p' "$state" | tail -1)
    last_check=$(sed -n 's/^last_check=//p' "$state" | tail -1)
    if [ $(( now - ${last_gc:-0} )) -gt $(( 30 * 86400 )) ]; then
        echo "[target-gc] 前回 gc から 30 日超のため target-gc を実行します"
        exec just target-gc
    fi
    # du -s target は数秒かかるので 1 日 1 回に間引く
    [ $(( now - ${last_check:-0} )) -lt 86400 ] && exit 0
    kb=$(du -sk target 2>/dev/null | cut -f1)
    # sed -i は GNU と BSD (macOS の host) で引数の形が違うので、3 行とも書き直す。一時ファイルに書いて
    # mv で置き換える (直接上書きすると、並行する guard が空の状態を読んで target-gc を起動する)
    printf 'baseline_kb=%s\nlast_gc=%s\nlast_check=%s\n' "${baseline_kb:-0}" "${last_gc:-0}" "$now" > "$state.$$" \
        && mv "$state.$$" "$state"
    ratio=${TARGET_GC_RATIO:-5}
    if [ "${baseline_kb:-0}" -gt 0 ] && [ "${kb:-0}" -gt $(( baseline_kb * ratio )) ]; then
        echo "[target-gc] target/ が baseline の ${ratio} 倍を超えました ($((kb / 1024)) MiB)"
        exec just target-gc
    fi
