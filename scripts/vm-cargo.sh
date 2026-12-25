#!/usr/bin/env bash
# cargo を、メモリと実行時間の上限の中で 1 本ずつ実行するための入口 (wrapper)。
# justfile のレシピは cargo をこの script 経由で呼ぶ。
#
# 実体 (本体) は VM の側で配られる。この script は本体を探して呼ぶだけで、本体が無い環境では
# そのまま cargo を呼ぶ (CI はこの形で動く)。repo ごとの違いは無く、どの repo にも同じ中身で置ける。
#
# 本体の探し方 (先に見つかった実行ファイルを使う):
#   1. 環境変数 VM_CARGO_IMPL (本体のパスの明示)
#   2. repo 内の plugins/*/bin/vm-cargo
#   3. PATH の vm-cargo (plugin の写しは古いことがあるので最後)
#
# 本体には VM_CARGO_SELF (この script の絶対パス) を渡す。本体は repo root の導出と、
# 同じ repo の cargo を 1 本に直列化するロックの対象に使う。
set -uo pipefail

# CI と、本体が起動した cargo の中からの再入では、何も足さずにそのまま cargo を呼ぶ
if [ -n "${CI:-}" ] || [ -n "${VM_CARGO_HELD:-}" ]; then
    exec cargo "$@"
fi

self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
root="$(cd "$(dirname "$0")/.." && pwd)"

impl="${VM_CARGO_IMPL:-}"
if [ -z "$impl" ]; then
    for candidate in "$root"/plugins/*/bin/vm-cargo; do
        if [ -x "$candidate" ]; then
            impl="$candidate"
            break
        fi
    done
fi
if [ -z "$impl" ]; then
    impl="$(command -v vm-cargo 2>/dev/null || true)"
fi
if [ -n "$impl" ] && [ -x "$impl" ]; then
    VM_CARGO_SELF="$self" exec "$impl" "$@"
fi

# 本体が無い VM で黙って上限が外れると、ビルドが環境の上限に当たって進まなくなるので、
# VM (FORGE=1) では警告を出す。CI・VM の外では今までどおり何も出さない
if [ "${FORGE:-}" = "1" ]; then
    echo "[vm-cargo] 警告: 本体 (vm-cargo) が見つからないので、メモリと実行時間の上限なしで cargo を実行します" >&2
fi
exec cargo "$@"
