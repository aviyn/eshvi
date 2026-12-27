//! The system's clipboard.

use ed_core::Clipboard;

#[derive(Default)]
pub struct System(Option<arboard::Clipboard>);

impl System {
    fn board(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.0.is_none() {
            self.0 = arboard::Clipboard::new().inspect_err(|e| log::warn!("no clipboard: {e}")).ok();
        }
        self.0.as_mut()
    }
}

impl Clipboard for System {
    fn get(&mut self) -> Option<String> {
        self.board()?.get_text().ok()
    }

    fn set(&mut self, text: &str) {
        if let Some(board) = self.board() {
            if let Err(error) = board.set_text(text) {
                log::warn!("nothing was copied: {error}");
            }
        }
    }
}
