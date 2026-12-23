#!/usr/bin/env bash
# ── Fjord · scripts/check.sh ─────────────────────────────────────────────────
# What must be clean before a commit, and before CI publishes a build
# (build-release.yml runs this first): rustfmt, the Slint formatter, clippy with
# warnings as errors, and all tests. All at the same time, so it takes about as
# long as the slowest one. Changes no source file; shows the output of what failed.
#
#   scripts/check.sh
#
# clippy builds in its own folder (<target>/clippy): two cargo runs in one folder
# wait for each other. The tests run with empty settings and cache folders, so they
# can neither read nor write the ones of whoever runs them.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 1

target="${CARGO_TARGET_DIR:-$PWD/target}"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

rust_format() { cargo fmt --check; }

slint_format() {
    local lsp f bad=0
    lsp=$(command -v slint-lsp || echo "$HOME/.cargo/bin/slint-lsp")
    if [[ ! -x "$lsp" ]]; then
        echo "slint-lsp isn't installed: cargo install slint-lsp --version <Fjord's Slint version> --locked"
        return 1
    fi
    for f in crates/fjord-app/ui/*.slint; do
        if ! { "$lsp" format "$f" >"$tmp/formatted.slint" && cmp -s "$tmp/formatted.slint" "$f"; }; then
            echo "not formatted: $f"
            bad=1
        fi
    done
    if ((bad)); then
        echo "Run: slint-lsp format -i crates/fjord-app/ui/*.slint"
        echo "($("$lsp" --version); it must be the version of Slint in Cargo.lock)"
    fi
    return "$bad"
}

clippy() {
    CARGO_TARGET_DIR="$target/clippy" \
        cargo clippy --workspace --all-targets --locked -- -D warnings
}

tests() {
    cargo test --workspace --locked --no-run &&
        XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache" \
            cargo test --workspace --locked --no-fail-fast
}

checks=(rust_format slint_format clippy tests)
for c in "${checks[@]}"; do
    (
        SECONDS=0
        "$c" >"$tmp/$c.log" 2>&1
        echo "$? $SECONDS" >"$tmp/$c.result"
    ) &
done
wait

failed=0
for c in "${checks[@]}"; do
    read -r status secs <"$tmp/$c.result"
    if ((status == 0)); then
        echo "ok      $c (${secs} s)"
    else
        failed=1
        echo "FAILED  $c (${secs} s)"
        sed 's/^/    /' "$tmp/$c.log"
    fi
done
awk '/^test result: ok/ { n += $4 } END { if (n) print n " tests passed" }' "$tmp/tests.log"
exit "$failed"
