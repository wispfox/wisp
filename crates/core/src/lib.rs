//! Discord protocol layer for Wisp.
//!
//! Nothing in here knows about a UI. Frontends log in through [`auth`], talk to
//! the REST API through [`http::Http`] and receive live events from
//! [`gateway::spawn`].

pub mod auth;
pub mod cdn;
pub mod emoji;
pub mod error;
pub mod gateway;
pub mod http;
mod inflate;
pub mod markdown;
pub mod model;
pub mod permissions;
mod ratelimit;
pub mod store;
pub mod text;
pub mod upload;

pub use auth::Token;
pub use error::{Error, Result};
