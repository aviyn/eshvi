//! What the drawing code draws, as plain data: grids, cells, highlights, cursor, modes and
//! windows. No UI or RPC dependencies. The `nvim` feature adds Neovim's redraw events, which
//! eshvi-n fills it from; eshvi is built without them.

mod editor;
mod event;
mod grid;
mod hl;

pub use editor::{Cmdline, Cursor, Editor, Margins, Message, PopupMenu, Scrolled, Severity, StatusSegment, Viewport, Window, WindowKind, DEFAULT_GRID};
pub use event::{ChunkStyle, FloatAnchor, OptionValue, PmItem, StyledChunk};
#[cfg(feature = "nvim")]
pub use event::RedrawEvent;
pub use grid::{Cell, Grid, LineCell};
pub use hl::{CursorShape, DefaultColors, HlAttr, HlId, ModeInfo, ResolvedColors, Underline};
