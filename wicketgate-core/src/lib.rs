//! # wicketgate-core
//!
//! The engine inside [Wicketgate](https://github.com/Keerthivasan-Venkitajalam/Wicketgate), as
//! pure code: it learns what each kind of page costs a site, rations the site's time, and keeps
//! the order of the line. The reverse proxy, the Cloudflare Worker and the WebAssembly package
//! all run this crate. The Python package is written separately and checked against it.
//!
//! It opens no connection, reads no clock, starts no thread and makes no random number. Time and
//! randomness are passed in, so the same calls always give the same answers. It needs `alloc`
//! and, without the default `std` feature, the `libm` feature for one square root.
//!
//! | Module | What it does |
//! |---|---|
//! | [`cost`] | Folds addresses into kinds of page and learns what each one costs |
//! | [`gate`] | The budget of time, and who may draw on it |
//! | [`line`] | At most so many requests at the site at once, and who goes next |
//! | [`pass`] | Signed cookies for visitors who waited or were let in |
//! | [`open`] | Paths that never wait |
//! | [`page`] | The waiting page |
//! | [`engine`] | Cost and budget together |
//! | [`door`] | All of it, for hosts that do one thing at a time |
//!
//! Most hosts only need [`Door`]:
//!
//! ```
//! use wicketgate_core::{Act, Door, Settings, Signer, Visit};
//!
//! let settings = Settings { protect: true, ..Settings::default() };
//! let mut door = Door::new(settings, Signer::from_secret(b"keep this the same"), 42, 0.0);
//! let visit = Visit {
//!     now_ms: 0.0,
//!     unix_s: 1_800_000_000,
//!     method: "GET",
//!     path: "/ada/compiler",
//!     query: None,
//!     ip: "203.0.113.7".parse().ok(),
//!     user_agent: "Firefox",
//!     accept: Some("text/html"),
//!     cookie: None,
//!     https: true,
//!     lane: None,
//! };
//! // Nobody else is here, so it may go to the site at once.
//! let Act::Go(token) = door.arrive(&visit).act else { panic!() };
//! door.answered(token, 200, None, 60.0);
//! door.finish(token, 8_192, 61.0);
//! assert_eq!(door.stats(61.0).shapes[0].label, "/ada/compiler");
//! ```

#![cfg_attr(not(any(feature = "std", test)), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod cost;
pub mod door;
pub mod engine;
pub mod gate;
pub mod line;
mod math;
pub mod open;
pub mod page;
pub mod pass;

pub use door::{Act, Door, Greeting, Reply, Settings, Stats, Visit};
pub use gate::{Lane, Limits, Verdict};
pub use pass::Signer;
