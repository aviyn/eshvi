//! The drawing that eshvi-n and eshvi share: text on the character grid, fonts, and the popups
//! (the completion menu, the command line, messages). It draws a `grid::Editor` and knows
//! neither Neovim nor eshvi's engine: each app fills the grid its own way.

pub mod agent_edits;
pub mod agent_panel;
pub mod agent_status;
pub mod agent_strip;
pub mod app_delegate;
pub mod blink;
pub mod bookmarks;
pub mod bottom_panel;
pub mod changes;
pub mod changes_popup;
pub mod cmdline;
pub mod code;
pub mod decorations;
pub mod diff_view;
pub mod explorer;
pub mod explorer_view;
pub mod file_clipboard;
pub mod file_dialog;
pub mod focus;
pub mod folders;
pub mod fonts;
pub mod git;
pub mod git_process;
pub mod icons;
pub mod images;
pub mod input;
pub mod links;
pub mod login_path;
pub mod lsp_popups;
pub mod markdown;
pub mod messages;
pub mod outline;
pub mod picker;
pub mod platform;
pub mod popup;
pub mod popupmenu;
pub mod problems;
pub mod quit_confirm;
pub mod renderer;
pub mod scm_view;
pub mod scrollbar;
pub mod shortcut;
pub mod side_bar;
pub mod state_file;
pub mod status_bar;
pub mod style;
pub mod tab_strip;
pub mod terminal_view;
pub mod title_bar;
pub mod trash_can;
pub mod tree_view;
pub mod tty;

// The tests color code as eshvi-n does.
#[cfg(test)]
extern crate self as ui;
#[cfg(test)]
#[path = "../../eshvi-n/src/syntect_colors.rs"]
mod syntect_colors;
