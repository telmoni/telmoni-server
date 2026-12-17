//! The shared pieces of every page, one concern a module: the fonts, class
//! lists, icons and brand; the preferences and their switches; both shells,
//! public and console, with the console's header, rail, side panels and
//! assistant window; and the widgets and wording pages share.

mod assistant_window;
mod brand;
mod classes;
mod console;
mod fonts;
mod header;
mod icons;
mod menu;
mod panel;
mod preferences;
mod public;
mod rail;
mod text;
mod widgets;

pub use self::{
    classes::*, console::*, fonts::*, icons::*, preferences::*, public::*, rail::*, text::*,
    widgets::*,
};
