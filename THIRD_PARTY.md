# Third-party software

The programs contain the crates listed in `Cargo.lock`. Nearly all of them are under MIT, Apache-2.0, BSD, ISC, Zlib
or Unicode-3.0. The main ones:

| Project | License |
| --- | --- |
| [sf-api](https://github.com/the-marenga/sf-api) | MIT |
| tokio, axum, hyper | MIT |
| serde, chrono, reqwest, anyhow, toml | MIT or Apache-2.0 |
| rustls | Apache-2.0, ISC or MIT |
| wry, tao, tray-icon | MIT or Apache-2.0, tao only Apache-2.0 |
| ring | Apache-2.0 and ISC |

Under other terms:

| Crate | License |
| --- | --- |
| cssparser, cssparser-macros, dtoa-short, option-ext, selectors | MPL-2.0, used unchanged, source on crates.io |
| webpki-root-certs | CDLA-Permissive-2.0 |

`cargo metadata --locked` prints the license of every single crate.
