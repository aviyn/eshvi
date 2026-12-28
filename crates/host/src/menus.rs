//! Which window's menus are the app's (macOS), and where what is chosen in them goes: each
//! window has menus of its own, and the one in front has its own installed.

use std::cell::RefCell;
use std::fmt::Display;
use std::sync::{mpsc, Mutex, Once, OnceLock};

use muda::{Menu, MenuEvent, MenuItem, Submenu};

use crate::open_windows::No;

thread_local!(
    /// The app's menu and its window's number: kept alive, as that window may be gone.
    static INSTALLED: RefCell<Option<(No, Menu)>> = const { RefCell::new(None) }
);

/// Where each window's chosen items go.
static ROUTES: Mutex<Vec<(No, mpsc::Sender<MenuEvent>, egui::Context)>> = Mutex::new(Vec::new());

/// A window's end of it.
pub struct Route {
    window: No,
    chosen: mpsc::Receiver<MenuEvent>,
}

impl Route {
    /// For window number `window`, which is woken when something is chosen in its menus.
    pub fn new(ctx: &egui::Context, window: No) -> Self {
        let (tx, chosen) = mpsc::channel();
        listen();
        ROUTES.lock().unwrap_or_else(|e| e.into_inner()).push((window, tx, ctx.clone()));
        Self { window, chosen }
    }

    /// The id that an item of this window must have.
    pub fn id(&self, of: impl Display) -> String {
        format!("eshvi-{}-{of}", self.window)
    }

    /// The items chosen since the last call.
    pub fn chosen(&self) -> impl Iterator<Item = MenuEvent> + '_ {
        self.chosen.try_iter()
    }

    /// Whether the app's menus are this window's.
    pub fn is_installed(&self) -> bool {
        INSTALLED.with(|i| i.borrow().as_ref().map(|(window, _)| *window)) == Some(self.window)
    }

    /// Make `menu` the app's. `window` and `help` are the ones that macOS knows apart: it lists
    /// the app's windows in one and puts its search field in the other. (`menu` is one that was
    /// just built: macOS adds items of its own to the Window menu whenever it is made that, so
    /// one put back would have them twice.)
    pub fn install(&self, menu: Menu, window: &Submenu, help: Option<&Submenu>) {
        menu.init_for_nsapp();
        window.set_as_windows_menu_for_nsapp();
        if let Some(help) = help {
            help.set_as_help_menu_for_nsapp();
        }
        INSTALLED.with(|i| *i.borrow_mut() = Some((self.window, menu)));
    }
}

impl Drop for Route {
    fn drop(&mut self) {
        ROUTES.lock().unwrap_or_else(|e| e.into_inner()).retain(|(w, ..)| *w != self.window);
    }
}

/// The window an item is of, from its id.
fn window_of(id: &str) -> Option<No> {
    id.strip_prefix("eshvi-")?.split('-').next()?.parse().ok()
}

const DOCK_NEW: &str = "dock-new-window";
static DOCK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// The menu of the app's icon in the Dock, above what macOS puts there (the windows, Quit): an
/// `NSMenu`, kept for good. `new_window` hears of its one item.
pub(crate) fn dock_menu(new_window: impl Fn() + Send + Sync + 'static) -> *mut std::ffi::c_void {
    use muda::ContextMenu;
    thread_local!(static MENU: std::cell::OnceCell<Submenu> = const { std::cell::OnceCell::new() });
    let _ = DOCK.set(Box::new(new_window));
    listen();
    MENU.with(|menu| {
        let menu = menu.get_or_init(|| {
            let menu = Submenu::new("Dock", true);
            let _ = menu.append(&MenuItem::with_id(DOCK_NEW, "New Window…", true, None));
            menu
        });
        menu.ns_menu()
    })
}

fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        MenuEvent::set_event_handler(Some(|e: MenuEvent| {
            if e.id.0 == DOCK_NEW {
                if let Some(new_window) = DOCK.get() {
                    new_window();
                }
                return;
            }
            let routes = ROUTES.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, tx, ctx)) = routes.iter().find(|(w, ..)| window_of(&e.id.0) == Some(*w)) {
                let _ = tx.send(e);
                ctx.request_repaint();
            }
        }));
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_item_says_whose_window_it_is_of() {
        assert_eq!(super::window_of("eshvi-12-3"), Some(12));
        assert_eq!(super::window_of("eshvi-1-30"), Some(1));
        assert_eq!(super::window_of("eshvi-4-NewWindow"), Some(4));
        assert_eq!(super::window_of("hide"), None);
    }
}
