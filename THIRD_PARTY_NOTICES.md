# Third-party notices

## smartmontools (smartctl)

SBHA includes unmodified files from the official smartmontools Windows release and runs `smartctl.exe` as a separate program. It is not linked into SBHA.

- **Version:** 7.5, 2025-04-30, r5714 (32-bit and 64-bit; the installer places the one that fits)
- **Files:** `smartctl.exe`, `drivedb.h`, `COPYING.txt`, `AUTHORS.txt`
- **Copyright:** (C) 2002-25 Bruce Allen, Christian Franke and others; see `tools\AUTHORS.txt`
- **Licence:** GNU General Public License, version 2 or later. Full text: `tools\COPYING.txt`
- **Website:** https://www.smartmontools.org/

**Source code.** The exact corresponding source is published by the smartmontools project:
https://github.com/smartmontools/smartmontools/releases/download/RELEASE_7_5/smartmontools-7.5.tar.gz

If you cannot obtain it there, SkylineBiz Private Limited (https://skylinebiz.in) will provide it on request, for at least three years after distributing this version, for no more than the cost of delivery.

**Origin and verification.** Taken from
https://github.com/smartmontools/smartmontools/releases/download/RELEASE_7_5/smartmontools-7.5.win32-setup.exe
(SHA-256 `896337fcc253220614cf8cdbd5cf2321c5aa326a37a04160a672a281e6104c70`). Checked on 2026-12-29: its OpenPGP signature is good, made on 2025-04-30 with the smartmontools signing key `0C95 77FD 2C4C FCB4 B9A5 9964 0A30 812E FF3A EFF5`, which has since expired. The `smartctl.exe` files also match the checksums inside that release.

| File | SHA-256 |
|---|---|
| smartctl.exe, 64-bit | `b5db94e5082c042be44994b7a4fa8f7b5c8e713b2ab1c9a560d8f7a7995ea27d` |
| smartctl.exe, 32-bit | `3084b7b54252cfaa9b1e50c3b4f555d84185ba12c82ebb0ebc0443102b573d12` |
| drivedb.h | `dd39c6a520d38895da61923fe26fe7c9c5eb3f42325f2e4477a06ed7a61966d0` |

**Updates.** This copy is fixed to version 7.5 and never updates itself. A newer version arrives only with a new SBHA release.

## Rust libraries

Compiled into SBHA, each under its own licence:

| Library | Version | Licence | Source |
|---|---|---|---|
| ascii | 1.1.0 | Apache-2.0 OR MIT | https://github.com/tomprogrammer/rust-ascii |
| base64 | 0.22.1 | MIT OR Apache-2.0 | https://github.com/marshallpierce/rust-base64 |
| bitflags | 2.13.3 | MIT OR Apache-2.0 | https://github.com/bitflags/bitflags |
| block-buffer | 0.10.4 | MIT OR Apache-2.0 | https://github.com/RustCrypto/utils |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | https://github.com/rust-lang/cfg-if |
| chunked_transfer | 1.6.0 | MIT OR Apache-2.0 | https://tangled.org/rwell.org/rust-chunked-transfer |
| cpufeatures | 0.2.17 | MIT OR Apache-2.0 | https://github.com/RustCrypto/utils |
| crypto-common | 0.1.7 | MIT OR Apache-2.0 | https://github.com/RustCrypto/traits |
| digest | 0.10.7 | MIT OR Apache-2.0 | https://github.com/RustCrypto/traits |
| equivalent | 1.0.3 | Apache-2.0 OR MIT | https://github.com/indexmap-rs/equivalent |
| form_urlencoded | 1.2.3 | MIT OR Apache-2.0 | https://github.com/servo/rust-url |
| generic-array | 0.14.7 | MIT | https://github.com/fizyk20/generic-array.git |
| getrandom | 0.2.17 | MIT OR Apache-2.0 | https://github.com/rust-random/getrandom |
| hashbrown | 0.16.1 | MIT OR Apache-2.0 | https://github.com/rust-lang/hashbrown |
| hmac | 0.12.1 | MIT OR Apache-2.0 | https://github.com/RustCrypto/MACs |
| httpdate | 1.0.4 | MIT OR Apache-2.0 | https://github.com/pyfisch/httpdate |
| idna | 1.1.0 | MIT OR Apache-2.0 | https://github.com/servo/rust-url/ |
| idna_adapter | 1.1.0 | Apache-2.0 OR MIT | https://github.com/hsivonen/idna_adapter |
| idna_mapping | 1.1.0 | (Apache-2.0 OR MIT) AND Unicode-3.0 | https://github.com/hsivonen/idna_mapping |
| indexmap | 2.11.4 | Apache-2.0 OR MIT | https://github.com/indexmap-rs/indexmap |
| itoa | 1.0.19 | MIT OR Apache-2.0 | https://github.com/dtolnay/itoa |
| log | 0.4.35 | MIT OR Apache-2.0 | https://github.com/rust-lang/log |
| memchr | 2.8.4 | Unlicense OR MIT | https://github.com/BurntSushi/memchr |
| native-tls | 0.2.13 | MIT OR Apache-2.0 | https://github.com/sfackler/rust-native-tls |
| once_cell | 1.21.4 | MIT OR Apache-2.0 | https://github.com/matklad/once_cell |
| pbkdf2 | 0.12.2 | MIT OR Apache-2.0 | https://github.com/RustCrypto/password-hashes/tree/master/pbkdf2 |
| percent-encoding | 2.3.2 | MIT OR Apache-2.0 | https://github.com/servo/rust-url/ |
| proc-macro2 | 1.0.113 | MIT OR Apache-2.0 | https://github.com/dtolnay/proc-macro2 |
| quote | 1.0.47 | MIT OR Apache-2.0 | https://github.com/dtolnay/quote |
| schannel | 0.1.26 | MIT | https://github.com/steffengy/schannel-rs |
| serde | 1.0.230 | MIT OR Apache-2.0 | https://github.com/serde-rs/serde |
| serde_core | 1.0.230 | MIT OR Apache-2.0 | https://github.com/serde-rs/serde |
| serde_derive | 1.0.230 | MIT OR Apache-2.0 | https://github.com/serde-rs/serde |
| serde_json | 1.0.157 | MIT OR Apache-2.0 | https://github.com/serde-rs/json |
| serde_spanned | 0.6.9 | MIT OR Apache-2.0 | https://github.com/toml-rs/toml |
| sha2 | 0.10.9 | MIT OR Apache-2.0 | https://github.com/RustCrypto/hashes |
| smallvec | 1.16.7 | MIT OR Apache-2.0 | https://github.com/smallvec/smallvec |
| subtle | 2.6.1 | BSD-3-Clause | https://github.com/dalek-cryptography/subtle |
| syn | 3.0.12 | MIT OR Apache-2.0 | https://github.com/dtolnay/syn |
| tiny_http | 0.12.2 | MIT OR Apache-2.0 | https://github.com/tiny-http/tiny-http |
| tinyvec | 1.13.3 | Zlib OR Apache-2.0 OR MIT | https://github.com/Lokathor/tinyvec |
| toml | 0.8.23 | MIT OR Apache-2.0 | https://github.com/toml-rs/toml |
| toml_datetime | 0.6.11 | MIT OR Apache-2.0 | https://github.com/toml-rs/toml |
| toml_edit | 0.22.27 | MIT OR Apache-2.0 | https://github.com/toml-rs/toml |
| toml_write | 0.1.2 | MIT OR Apache-2.0 | https://github.com/toml-rs/toml |
| typenum | 1.20.1 | MIT OR Apache-2.0 | https://github.com/paholg/typenum |
| unicode-bidi | 0.3.18 | MIT OR Apache-2.0 | https://github.com/servo/unicode-bidi |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | https://github.com/dtolnay/unicode-ident |
| unicode-joining-type | 1.0.0 | Apache-2.0 | https://github.com/yeslogic/unicode-joining-type |
| unicode-normalization | 0.1.26 | (MIT OR Apache-2.0) AND Unicode-3.0 | https://github.com/unicode-rs/unicode-normalization |
| ureq | 2.12.1 | MIT OR Apache-2.0 | https://github.com/algesten/ureq |
| url | 2.5.9 | MIT OR Apache-2.0 | https://github.com/servo/rust-url |
| utf8_iter | 1.0.4 | Apache-2.0 OR MIT | https://github.com/hsivonen/utf8_iter |
| version_check | 0.9.5 | MIT/Apache-2.0 | https://github.com/SergioBenitez/version_check |
| widestring | 1.2.1 | MIT OR Apache-2.0 | https://github.com/VoidStarKat/widestring-rs |
| windows-service | 0.7.0 | MIT OR Apache-2.0 | https://github.com/mullvad/windows-service-rs |
| windows-sys | 0.52.0 | MIT OR Apache-2.0 | https://github.com/microsoft/windows-rs |
| windows-sys | 0.59.0 | MIT OR Apache-2.0 | https://github.com/microsoft/windows-rs |
| windows-targets | 0.52.6 | MIT OR Apache-2.0 | https://github.com/microsoft/windows-rs |
| windows_i686_gnu | 0.52.6 | MIT OR Apache-2.0 | https://github.com/microsoft/windows-rs |
| winnow | 0.7.15 | MIT | https://github.com/winnow-rs/winnow |
| zmij | 1.0.23 | MIT | https://github.com/dtolnay/zmij |
