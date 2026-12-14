//! Foundation types for CrabbyFiles: geometry, color, crypto, TLS.
//!
//! Shared by the renderer, text engine, UI engine, and application
//! layers. Pure Rust throughout: our own engine code plus, since
//! ADR 0002, audited pure-Rust crypto crates behind the internal
//! APIs in [`crypto`], [`aes`], and [`verify`] (no C, no
//! frameworks; see docs/DEPENDENCY_AUDIT.md).

pub mod aes;
pub mod color;
pub mod config;
pub mod crypto;
pub mod display;
pub mod geometry;
pub mod i18n;
pub mod p256;
pub mod tls;
pub mod tls_client;
pub mod verify;

pub use color::Color;
pub use config::{Config, ConfigError, Value as ConfigValue};
pub use display::{env_scale_override, parse_scale_override, ScaleFactor};
pub use geometry::{Point, Rect, Size};
pub use i18n::{
    format_date, format_date_long, format_integer, format_number, is_rtl_language,
    month_name_short, plural_category, Date, Direction, Locale, MessageCatalog, PluralCategory,
};
