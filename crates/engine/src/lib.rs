//! The text behind breadedit: changing it, finding in it, and never losing it.

mod colour;
mod drafts;
mod file;
mod find;
mod moves;
mod spell;
mod text;
mod view;

pub use colour::{Colours, Kind, Span};
pub use drafts::{Draft, Drafts};
pub use file::{Encoding, Ending, Format, Loaded, Problem, Stamp, load, save};
pub use find::{Find, find_all, replacements};
pub use spell::{Spelling, dictionary};
pub use text::{Selection, Text};
pub use view::{Cell, Row, Shown, Spot, View, lay_out};
