//! The shared pieces of every page, one concern a module: the fonts, class
//! lists, icons and brand; the look's switches; and the public shell.

pub mod brand;
mod classes;
mod fonts;
mod header;
mod icons;
mod preferences;
mod public;
pub mod shared_icons;

pub use self::{classes::*, fonts::*, header::*, icons::*, public::*};
