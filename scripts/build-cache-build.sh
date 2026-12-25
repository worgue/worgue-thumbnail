#!/usr/bin/env bash
# GitHub Actions の arm64 runner の container の中で、VM と同じ配置 (checkout = /app、
# HOME = /home/forge) にして sccache つきでビルドし、結果を置き場 (S3) に書く。
# .github/workflows/build-cache.yml が呼ぶ。project に依らない (ビルドするコマンドは
# scripts/build-cache-commands.txt)。
#
# 出力の決まり: バケット名とアカウント ID を log に出さない (公開 repo では Actions の log も
# 公開される)。sccache の stats とエラーの行は mask を通す。
#
# sccache の鍵を VM と一致させるための決まり:
# - CARGO_ で始まる環境変数を置かない (鍵に入る)
# - rustflags は VM の ~/.cargo/config.toml と同じ (mold)
# - キャッシュの対象は Rust だけ (C は assembler の版が鍵に入り、VM と一致しない)
set -euo pipefail

: "${SCCACHE_BUCKET:?}" "${SCCACHE_REGION:?}" "${SCCACHE_S3_KEY_PREFIX:?}"

# バケット名 (全体をそのまま) → アカウント ID の順に伏せる。先に ID だけを置換すると、
# バケット名の一部が変わって secret の完全一致が崩れ、残りが log に出る
bucket_re="$(printf '%s' "$SCCACHE_BUCKET" | sed -e 's/[][\.*^$/]/\\&/g')"
mask() { sed -E -e "s/$bucket_re/<bucket>/g" -e 's/\b[0-9]{12}\b/<account>/g'; }

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
    build-essential cmake pkg-config libssl-dev perl ca-certificates curl git >/dev/null

mkdir -p "$HOME/.local/bin" "$HOME/.local/share/mold" "$HOME/.cargo"
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

# mold (VM と同じ置き方)
tar -xzf /tools/mold.tar.gz -C "$HOME/.local/share/mold" --strip-components=1
ln -sf "$HOME/.local/share/mold/bin/mold" "$HOME/.local/bin/mold"
ln -sf "$HOME/.local/share/mold/bin/mold" "$HOME/.local/bin/ld.mold"

# VM の ~/.cargo/config.toml と同じ rustflags (引数として鍵に入る)
triple="$(uname -m)-unknown-linux-gnu"
cat > "$HOME/.cargo/config.toml" <<TOML
[target.$triple]
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
TOML

/tools/rustup-init -y --no-modify-path --profile minimal --default-toolchain none
cd /app
git config --global --add safe.directory /app
rustup toolchain install

tar -xzf /tools/sccache.tar.gz -C /tmp
install -m 755 /tmp/sccache-v*/sccache "$HOME/.local/bin/sccache"

export SCCACHE_IDLE_TIMEOUT=0
# 書き込みの失敗の理由を残す (stats には件数しか出ない)
export SCCACHE_LOG=warn

# build-cache-commands.txt のコマンドを全部ビルドし、stats を /out に書く ($1 = 何回目か)
build_all() {
    export SCCACHE_ERROR_LOG="/out/sccache-$1.log"
    # 起動・停止の出力にも Cache location (バケット名と prefix) が出るので mask を通す
    sccache --start-server 2>&1 | mask
    local start t line
    start=$(date +%s)
    echo "== $1 回目" | tee -a /out/timing.txt
    while IFS= read -r line; do
        case "$line" in
            "" | "#"*) continue ;;
            "cargo "*) ;;
            *)
                echo "build-cache-commands.txt: cargo で始まらない行: $line" >&2
                exit 1
                ;;
        esac
        echo "::group::$line"
        t=$(date +%s)
        # shellcheck disable=SC2086  # 行を単語に分けて cargo の引数にする
        RUSTC_WRAPPER="$HOME/.local/bin/sccache" $line
        echo "$line: $(($(date +%s) - t)) 秒" | tee -a /out/timing.txt
        echo "::endgroup::"
    done < /app/scripts/build-cache-commands.txt
    echo "合計: $(($(date +%s) - start)) 秒" | tee -a /out/timing.txt

    sccache --show-stats | mask | tee /out/stats.txt
    sccache --stop-server 2>&1 | mask
    df -h / | tail -1
}

# 失敗の理由の行を出す。1 件が複数行のことがあるので、時刻で始まる行から次の時刻の行までを 1 件として扱う。
# 置き場に無い鍵の警告 (NotFound) は miss のたびに出るので除く
show_errors() {
    awk '/^\[[0-9]+-/ { if (rec != "") print rec; rec = $0; next } { rec = rec " " $0 } END { if (rec != "") print rec }' "$1" \
        | grep -v NotFound | grep -iE "error|fail" \
        | mask | cut -c1-800 | tail -20 >&2 || true
}

# 書き込みに失敗した crate は、キャッシュに無いまま VM で miss になる。sccache 0.21.0 は書き込みを
# やり直さないので、ここで target/ を消してビルドし直す (書けた分は hit で読むだけ)
max_attempts=3
attempt=1
while true; do
    build_all "$attempt"
    errors=$(sed -n 's/^Cache write errors *//p' /out/stats.txt)
    if [ -z "$errors" ]; then
        echo "sccache の stats から Cache write errors を読めない" >&2
        exit 1
    fi
    [ "$errors" = "0" ] && break
    echo "置き場への書き込みに失敗した: ${errors} 件 (${attempt} 回目 / 最大 ${max_attempts} 回)" >&2
    show_errors "/out/sccache-$attempt.log"
    if [ "$attempt" -ge "$max_attempts" ]; then
        echo "書き込みの失敗が残っている。キャッシュは揃っていない" >&2
        exit 1
    fi
    attempt=$((attempt + 1))
    # 全件の書き直し (月次) では、やり直しは書けた分を読む (外さないと、また全件をコンパイルする)
    unset SCCACHE_RECACHE
    # workspace の外の独立 crate の target/ も消す
    find /app -type d -name target -prune -exec test -f '{}/CACHEDIR.TAG' \; -exec rm -rf '{}' +
done
