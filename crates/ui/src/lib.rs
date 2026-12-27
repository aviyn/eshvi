//! The drawing that eshvi-n and eshvi share: text on the character grid, fonts, and the popups
//! (the completion menu, the command line, messages). It draws a `grid::Editor` and knows
//! neither Neovim nor eshvi's engine: each app fills the grid its own way.

pub mod cmdline;
pub mod code;
pub mod fonts;
pub mod images;
pub mod markdown;
pub mod messages;
pub mod popup;
pub mod popupmenu;
pub mod renderer;
pub mod scrollbar;
pub mod style;
pub mod tty;
