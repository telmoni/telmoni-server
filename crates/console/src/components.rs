//! The shared pieces of every page, one concern a module: the fonts, class
//! lists, icons and brand; the preferences and their switches; both shells,
//! public and console, with the console's rail, side panels and
//! assistant window; and the widgets and wording pages share.

mod assistant_window;
mod classes;
mod console;
mod header;
mod icons;
mod menu;
mod panel;
mod preferences;
mod public;
mod rail;
mod text;
mod widgets;

pub use self::{classes::*, console::*, icons::*, preferences::*, public::*, text::*, widgets::*};
pub use telmoni_docs::{GEIST_MONO, INTER, SPLASH_FRAME, brand};
