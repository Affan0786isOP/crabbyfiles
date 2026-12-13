//! Foundation types for Unify Explorer: geometry and color.
//!
//! Everything in this crate is dependency-free (std only) and shared by the
//! renderer, text engine, UI engine, and application layers.

pub mod color;
pub mod config;
pub mod crypto;
pub mod geometry;

pub use color::Color;
pub use config::{Config, ConfigError, Value as ConfigValue};
pub use geometry::{Point, Rect, Size};
