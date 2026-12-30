#!/usr/bin/env bash
# Builds everything locally, on Windows with Git Bash. No CI.
#   dist/sbha-setup.exe             the only file end users need
#   dist/SBHA-<version>-windows.zip the unpacked folder (Install-SBHA.bat)
#   dist/sbha-<version>-source.zip  source
#   dist/smartctl-7.5-windows.zip   the bundled smartctl, for building from a git clone
#   dist/SHA256SUMS
# Needs rustup with toolchain 1.77.2-i686-pc-windows-gnu (last with Windows 7 support).
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="$PWD/target"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
OUT=target/release
# Leaves this computer's folder names out of the programs.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$(cygpath -w "$HOME")=~"
PAY=target/payload
TAR="$(cygpath -u "$SYSTEMROOT")/System32/tar.exe"   # bsdtar, can write zip

# Git holds no binaries. A fresh clone gets smartctl.exe from the release (needs
# the GitHub command line, signed in); the checksums below are in git.
if [ ! -f third_party/smartmontools/x64/smartctl.exe ]; then
  echo "== fetching smartctl"
  mkdir -p target/fetch
  gh release download v0.2.0 -R skylinebiz/sbha-client -p smartctl-7.5-windows.zip -D target/fetch --clobber
  "$TAR" -xf target/fetch/smartctl-7.5-windows.zip -C third_party/smartmontools
fi

echo "== smartmontools files are the verified originals"
(cd third_party/smartmontools && sha256sum --quiet -c SHA256SUMS)

echo "== agent: test and build"
cargo test --locked -q -p sbha
cargo build --locked --release -p sbha -p stamp
rm -rf "$PAY" dist && mkdir -p "$PAY/tools" dist
cp "$OUT/sbha.exe" "$PAY/"
"$OUT/stamp.exe" "$PAY/sbha.exe" asInvoker "SkylineBiz Health Agent"
cp -r third_party/smartmontools/{x64,x86,drivedb.h,COPYING.txt,AUTHORS.txt} "$PAY/tools/"
cp packaging/*.bat README.md INSTALL.md RELEASE_NOTES.md THIRD_PARTY_NOTICES.md LICENSE examples/config.example.toml "$PAY/"

echo "== installer: test and build with embedded files"
export SBHA_PAYLOAD="$(cygpath -m "$PWD/$PAY")"
# Windows wants elevation for 32-bit programs called "setup"; the tests need none.
__COMPAT_LAYER=RunAsInvoker cargo test --locked -q -p sbha-setup
cargo build --locked --release -p sbha-setup
cp "$OUT/sbha-setup.exe" dist/
"$OUT/stamp.exe" dist/sbha-setup.exe requireAdministrator "SkylineBiz Health Agent Setup"

echo "== archives"
rm -rf target/zip && mkdir -p target/zip && cp -r "$PAY" target/zip/SBHA
"$TAR" -a -c -f "dist/SBHA-$VERSION-windows.zip" -C target/zip SBHA
"$TAR" -a -c -f "dist/sbha-$VERSION-source.zip" Cargo.toml Cargo.lock rust-toolchain.toml .gitignore .gitattributes \
  README.md INSTALL.md RELEASE_NOTES.md THIRD_PARTY_NOTICES.md LICENSE crates examples packaging scripts third_party
(cd third_party/smartmontools && "$TAR" -a -c -f ../../dist/smartctl-7.5-windows.zip x64 x86 COPYING.txt AUTHORS.txt)
(cd dist && sha256sum -- *.exe *.zip | sed 's/ \*/  /' > SHA256SUMS && cat SHA256SUMS)
