#!/usr/bin/env bash
# Install the pinned Kani Rust Verifier used by tools/check-rust-proofs.sh.
#
# The direct Rust proof harnesses named in the `rustProof` column of spec/laws.tsv are run by
# Kani 0.69.0. This script downloads the exact release tarball (checksum below), installs the beta
# toolchain that release was built for, and links cargo-kani beside the driver so `cargo kani`
# works without modifying the repository toolchain.
set -euo pipefail

VERSION="0.69.0"
SHA256="1e1085ea784c153027bc0160b37fc530efbebad31751158f2a8063684de23e35"
TOOLCHAIN="beta-2026-12-22"
TARGET_TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
case "$TARGET_TRIPLE" in
  x86_64-unknown-linux-gnu) ASSET="kani-${VERSION}-x86_64-unknown-linux-gnu.tar.gz" ;;
  *)
    echo "install-kani: unsupported host $TARGET_TRIPLE (pinned asset is x86_64 Linux)" >&2
    exit 2
    ;;
esac

DEST="${KANI_HOME:-$HOME/.local/kani-${VERSION}}"
if [[ ! -x "$DEST/bin/kani-driver" ]]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  url="https://github.com/model-checking/kani/releases/download/kani-${VERSION}/${ASSET}"
  echo "install-kani: downloading $url"
  curl -sSfL --retry 3 --max-time 600 "$url" -o "$tmp/kani.tar.gz"
  echo "${SHA256}  $tmp/kani.tar.gz" | sha256sum -c -
  mkdir -p "$DEST"
  tar -xzf "$tmp/kani.tar.gz" -C "$DEST" --strip-components=1
fi

rustup toolchain list | grep -q "^${TOOLCHAIN}" || \
  rustup toolchain install "$TOOLCHAIN" --profile minimal
toolchain_dir="$(rustup toolchain list -v | awk -v t="$TOOLCHAIN" 'index($1, t) == 1 {print $2; exit}')"
if [[ -z "$toolchain_dir" || ! -d "$toolchain_dir" ]]; then
  echo "install-kani: could not resolve the ${TOOLCHAIN} toolchain directory" >&2
  exit 1
fi
ln -sfn "$toolchain_dir" "$DEST/toolchain"
ln -sf kani-driver "$DEST/bin/cargo-kani"
echo "install-kani: ready at $DEST (version $VERSION)"
echo "export PATH=\"$DEST/bin:\$HOME/.cargo/bin:\$PATH\""
