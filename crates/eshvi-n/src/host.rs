//! One event loop for all windows. macOS takes windows and their events on one thread, and
//! winit has one loop a process, so each window is an eframe app of its own (its own
//! `egui::Context`, fonts, theme and focus), and this hands each the events that are for it.
//!
//! What eframe, made for one app a process, doesn't do by itself:
//! - `create_native` wants the `EventLoop`, which is gone once it runs: a number of apps is made
//!   before (`SPARES`), each a window only once it is opened.
//! - A closed app asks the loop to end at its next event: it gets none, and is dropped.
//! - Each app sets when the loop wakes next: the earliest of them counts.
//! - A repaint request doesn't say which app's it is: `Repaints` does.
//! - A panic in one window would end all: it is caught, and only that window closes.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::{EframeWinitApplication, UserEvent};
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use crate::app::{Options, VimApp};
use crate::config::Config;
use crate::menu::{MenuBar, MenuCommand};
use crate::join::{Asked, Door, Ticket};
use crate::last_windows::LastWindows;
use crate::open_windows::{No, On, Request, Seat, Shared, Task};

/// How many windows can be opened until Eshvi-n is started again. (One not yet opened is a few
/// hundred bytes: no window, no graphics.)
const SPARES: usize = 256;

/// What a spare becomes.
enum What {
    Vim { request: Request, config: Box<Config>, config_error: Option<String> },
    /// Says that the window of `request` is gone, and why; opens it again if asked to.
    Trouble { request: Request, title: String, why: String },
}

/// Filled in when the spare is opened, for the closures made with it.
type Slot = Rc<RefCell<Option<What>>>;

/// The window a spare became, as its creator says.
type Born = Rc<RefCell<Option<(No, Option<WindowId>)>>>;

struct Spare {
    app: EframeWinitApplication<'static>,
    slot: Slot,
    born: Born,
}

struct Live {
    no: No,
    window: Option<WindowId>,
    app: EframeWinitApplication<'static>,
    /// When it wants to be woken.
    wake: ControlFlow,
    request: Request,
    /// It only says that a window is gone.
    trouble: bool,
    /// The `eshvi-n` that asked for it and waits for it (dropped with the window, which tells it).
    ticket: Option<Ticket>,
}

/// Repaint requests with the window they are from.
type Repaints = Arc<Mutex<Vec<(No, egui::ViewportId, Instant, u64)>>>;

struct Host {
    spares: Vec<Spare>,
    live: Vec<Live>,
    shared: Shared,
    repaints: Repaints,
    first: Option<Request>,
    /// What new windows are like that come from outside.
    plain: Request,
    door: Door,
    /// Where the open windows are noted for the next start; `None`: they aren't.
    last: Option<LastWindows>,
    /// Open those of the last time instead of `first`.
    again: bool,
}

/// Run Eshvi-n, beginning with a window for `first`, until the last one closes. `door` has what is
/// asked for from outside. `last` is to note the windows in, and `again`: open those of the last
/// time instead, if there are any.
pub fn run(first: Request, door: Door, last: Option<LastWindows>, again: bool) -> anyhow::Result<()> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    panics::remember();
    let shared = Shared::default();
    let repaints = Repaints::default();
    let spares: Vec<Spare> = (0..SPARES).map(|_| spare(&event_loop, &shared, &repaints)).collect();
    shared.set_spares(spares.len());
    {
        // (Any event will do: what is asked for is looked at after each.)
        let proxy = event_loop.create_proxy();
        door.set_wake(Box::new(move || {
            let event = UserEvent::RequestRepaint { viewport_id: egui::ViewportId::ROOT, when: Instant::now(), cumulative_pass_nr: 0 };
            let _ = proxy.send_event(event);
        }));
    }
    #[cfg(target_os = "macos")]
    delegate::extend(&shared, &door);
    let plain = Request { pos: None, size: crate::open_windows::SIZE, fullscreen: false, ..first.clone() };
    let mut host = Host { spares, live: Vec::new(), shared, repaints, first: Some(first), plain, door, last, again };
    event_loop.run_app(&mut host)?;
    Ok(())
}

fn spare(event_loop: &EventLoop<UserEvent>, shared: &Shared, repaints: &Repaints) -> Spare {
    let (slot, born) = (Slot::default(), Born::default());
    let options = options(slot.clone());
    let creator = {
        let (slot, born, shared, repaints) = (slot.clone(), born.clone(), shared.clone(), repaints.clone());
        let proxy = Mutex::new(event_loop.create_proxy());
        move |cc: &eframe::CreationContext<'_>| -> Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
            let what = slot.take().ok_or("a window that nobody asked for")?;
            let request = match &what {
                What::Vim { request, .. } | What::Trouble { request, .. } => request.clone(),
            };
            let on = match &what {
                What::Trouble { .. } => On::Nothing,
                What::Vim { .. } if request.with_args => On::Files(&request.folder),
                What::Vim { .. } => On::Folder(&request.folder),
            };
            let seat = shared.add(&cc.egui_ctx, on);
            seat.placed(request.place());
            let no = seat.no();
            *born.borrow_mut() = Some((no, cc.winit_window().map(|w| w.id())));
            cc.egui_ctx.set_request_repaint_callback(move |info| {
                let when = Instant::now() + info.delay;
                let pass = info.current_cumulative_pass_nr;
                repaints.lock().unwrap_or_else(|e| e.into_inner()).push((no, info.viewport_id, when, pass));
                let event = UserEvent::RequestRepaint { viewport_id: info.viewport_id, when, cumulative_pass_nr: pass };
                let _ = proxy.lock().unwrap_or_else(|e| e.into_inner()).send_event(event);
            });
            Ok(match what {
                What::Vim { request, config, config_error } => {
                    crate::prepare_egui(&cc.egui_ctx);
                    if request.fullscreen {
                        // (Not as it is made: it would be made as large as the screen, and go back to that.)
                        seat.fill();
                    }
                    Box::new(VimApp::new(cc, Options { request, config: *config, config_error }, seat))
                }
                What::Trouble { request, title, why } => Box::new(Trouble { menu_bar: MenuBar::new(&cc.egui_ctx, seat.no()), seat, request, title, why }),
            })
        }
    };
    Spare { app: eframe::create_native("Eshvi-n", options, Box::new(creator), event_loop), slot, born }
}

/// A spare's, whose window will look as what is in `slot` by then says.
fn options(slot: Slot) -> eframe::NativeOptions {
    eframe::NativeOptions {
        window_builder: Some(Box::new(move |viewport| match &*slot.borrow() {
            Some(what) => dress(viewport, what),
            None => viewport,
        })),
        // (The Dock's icon: eframe takes it from here, not from the window as built above, and
        // puts egui's own there without one.)
        viewport: with_icon(egui::ViewportBuilder::default()),
        ..Default::default()
    }
}

/// With Eshvi-n's icon (read once: there are many spares).
fn with_icon(viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
    thread_local!(static ICON: Option<Arc<egui::IconData>> = crate::icon().map(Arc::new));
    match ICON.with(Clone::clone) {
        Some(icon) => viewport.with_icon(icon),
        None => viewport,
    }
}

/// The OS window's looks.
fn dress(viewport: egui::ViewportBuilder, what: &What) -> egui::ViewportBuilder {
    let mut viewport = with_icon(viewport).with_title("Eshvi-n");
    let request = match what {
        What::Vim { request, config, .. } => {
            viewport = viewport.with_inner_size(request.size);
            if config.window.titlebar().is_some() {
                // Content extends under a transparent title bar; the app paints its
                // own thin bar there and the traffic-light buttons stay.
                viewport = viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
            }
            request
        }
        What::Trouble { request, .. } => {
            viewport = viewport.with_inner_size([520.0, 240.0]);
            request
        }
    };
    match request.pos {
        Some(pos) => viewport.with_position(pos),
        None => viewport,
    }
}

/// The earliest of what the windows want.
fn earliest(wakes: impl Iterator<Item = ControlFlow>) -> ControlFlow {
    wakes.fold(ControlFlow::Wait, |all, one| match (all, one) {
        (ControlFlow::Poll, _) | (_, ControlFlow::Poll) => ControlFlow::Poll,
        (ControlFlow::WaitUntil(a), ControlFlow::WaitUntil(b)) => ControlFlow::WaitUntil(a.min(b)),
        (ControlFlow::Wait, other) | (other, ControlFlow::Wait) => other,
    })
}

impl Host {
    /// Make a spare the window of `what`, which `ticket`'s caller waits for.
    fn open(&mut self, event_loop: &ActiveEventLoop, what: What, ticket: Option<Ticket>) {
        let Some(Spare { mut app, slot, born }) = self.spares.pop() else {
            log::error!("no more windows can be opened");
            return;
        };
        self.shared.set_spares(self.spares.len());
        let (request, trouble) = match &what {
            What::Vim { request, .. } => (request.clone(), false),
            What::Trouble { request, .. } => (request.clone(), true),
        };
        *slot.borrow_mut() = Some(what);
        event_loop.set_control_flow(ControlFlow::Wait);
        let opened = panics::caught(|| app.resumed(event_loop));
        let born = born.take();
        match (opened, born) {
            (Ok(()), Some((no, window))) => {
                self.live.push(Live { no, window, app, wake: event_loop.control_flow(), request, trouble, ticket });
            }
            (Ok(()), None) => log::error!("a window didn't open"),
            (Err(why), born) => {
                let _ = panics::caught(move || drop(app));
                if let Some((no, _)) = born {
                    self.shared.closed(no);
                }
                self.tell(event_loop, trouble, request, ticket, "This window couldn't be opened", why);
            }
        }
    }

    fn open_vim(&mut self, event_loop: &ActiveEventLoop, request: Request, ticket: Option<Ticket>) {
        let (config, config_error) = crate::config::load();
        self.open(event_loop, What::Vim { request, config: Box::new(config), config_error }, ticket);
    }

    /// The windows of the last time. `false`: there are none.
    fn open_last(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let windows = self.last.as_ref().filter(|_| self.again).map(LastWindows::to_open).unwrap_or_default();
        let screens: Vec<[f32; 4]> = event_loop
            .available_monitors()
            .map(|m| {
                let (pos, size) = (m.position().to_logical::<f32>(m.scale_factor()), m.size().to_logical::<f32>(m.scale_factor()));
                [pos.x, pos.y, size.width, size.height]
            })
            .collect();
        for w in &windows {
            let place = crate::last_windows::fit(w.place, &screens);
            self.open_vim(event_loop, self.plain.clone().on_folder(w.folder.clone()).at(place), None);
        }
        self.shared.all_opened();
        !windows.is_empty()
    }

    /// Something asked for from outside the windows.
    fn asked(&mut self, event_loop: &ActiveEventLoop, asked: Asked) {
        match asked {
            Asked::Joined(message, ticket) if message.only_show => {
                self.shared.show_front();
                ticket.shown();
            }
            Asked::Joined(message, ticket) if self.shared.show_folder(&message.request) => ticket.shown(),
            Asked::Joined(_, ticket) if self.spares.is_empty() => ticket.refused(),
            Asked::Joined(message, mut ticket) => {
                // (It may have given up, and opened the window itself.)
                if ticket.opening() {
                    let pos = message.request.pos.or_else(|| self.shared.beside_front());
                    self.open_vim(event_loop, Request { pos, ..message.request }, Some(ticket));
                    self.shared.show_front();
                }
            }
            Asked::NewWindow => {
                self.shared.give(Task::NewWindow);
            }
            Asked::Paths(paths) => {
                let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_dir());
                for folder in folders {
                    let request = Request { pos: self.shared.beside_front(), ..self.plain.clone() }.on_folder(folder);
                    if !self.shared.show_folder(&request) {
                        self.open_vim(event_loop, request, None);
                    }
                }
                let homeless: Vec<_> = files.into_iter().filter(|f| !self.shared.give(Task::OpenFile(f.clone()))).collect();
                if !homeless.is_empty() {
                    self.open_vim(event_loop, self.plain.clone().on_files(&homeless), None);
                }
            }
        }
    }

    /// A window is gone: say so in one that takes its place (not for one that says so itself).
    fn tell(&mut self, event_loop: &ActiveEventLoop, trouble: bool, request: Request, ticket: Option<Ticket>, title: &str, why: String) {
        log::error!("{title}: {why}");
        if !trouble {
            self.open(event_loop, What::Trouble { request, title: title.to_owned(), why }, ticket);
        }
    }

    /// Give window `i` an event. `false`: it panicked, and is gone.
    fn give(&mut self, event_loop: &ActiveEventLoop, i: usize, event: impl FnOnce(&mut EframeWinitApplication<'static>)) -> bool {
        let live = &mut self.live[i];
        // (Its own, as if it were alone: an event it does nothing about leaves the time as it is.)
        event_loop.set_control_flow(live.wake);
        let given = panics::caught(|| event(&mut live.app));
        live.wake = event_loop.control_flow();
        let Err(why) = given else { return true };
        let Live { no, app, request, trouble, ticket, .. } = self.live.remove(i);
        let _ = panics::caught(move || drop(app));
        self.shared.closed(no);
        self.tell(event_loop, trouble, request, ticket, "This window ran into an error and was closed", why);
        false
    }

    /// Give every window an event.
    fn give_all(&mut self, event_loop: &ActiveEventLoop, event: impl Fn(&mut EframeWinitApplication<'static>)) {
        let mut i = 0;
        // (One opened meanwhile, to say that another is gone, is at the end: it gets it too.)
        while i < self.live.len() {
            if self.give(event_loop, i, &event) {
                i += 1;
            }
        }
    }

    /// After events: drop the windows that closed, open those asked for, and say when to wake.
    fn settle(&mut self, event_loop: &ActiveEventLoop) {
        while let Some(i) = self.live.iter().position(|w| !self.shared.is_open(w.no)) {
            let gone = self.live.remove(i);
            let _ = panics::caught(move || drop(gone));
        }
        for request in self.shared.take_wanted() {
            self.open_vim(event_loop, request, None);
        }
        // (Not before the first window.)
        if self.first.is_none() {
            for asked in self.door.take() {
                self.asked(event_loop, asked);
            }
        }
        if self.live.is_empty() {
            event_loop.exit();
        }
        let note = self.last.as_mut().and_then(|last| last.now(self.shared.layout(), Instant::now()));
        let wakes = self.live.iter().map(|w| w.wake).chain(note.map(ControlFlow::WaitUntil));
        event_loop.set_control_flow(earliest(wakes));
    }

    fn repaint(&mut self, event_loop: &ActiveEventLoop) {
        let asked = std::mem::take(&mut *self.repaints.lock().unwrap_or_else(|e| e.into_inner()));
        for (no, viewport_id, when, cumulative_pass_nr) in asked {
            if let Some(i) = self.live.iter().position(|w| w.no == no) {
                self.give(event_loop, i, |app| {
                    app.user_event(event_loop, UserEvent::RequestRepaint { viewport_id, when, cumulative_pass_nr })
                });
            }
        }
    }
}

impl ApplicationHandler<UserEvent> for Host {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        match self.first.take() {
            Some(request) => {
                // Started by opening something with it: that comes instead of the usual window.
                let asked = self.door.take();
                let opened = asked.iter().any(|a| match a {
                    Asked::Paths(paths) => !paths.is_empty(),
                    Asked::Joined(message, _) => !message.only_show,
                    Asked::NewWindow => false,
                });
                if request.with_args || (!opened && !self.open_last(event_loop)) {
                    self.open_vim(event_loop, request, None);
                }
                for asked in asked {
                    self.asked(event_loop, asked);
                }
            }
            None => self.give_all(event_loop, |app| app.resumed(event_loop)),
        }
        self.settle(event_loop);
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.give_all(event_loop, |app| app.suspended(event_loop));
        self.settle(event_loop);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.give_all(event_loop, |app| app.new_events(event_loop, cause));
        if !self.live.is_empty() {
            self.settle(event_loop);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::RequestRepaint { .. } => self.repaint(event_loop),
            UserEvent::AccessKitActionRequest(event) => {
                if let Some(i) = self.live.iter().position(|w| w.window == Some(event.window_id)) {
                    self.give(event_loop, i, |app| app.user_event(event_loop, UserEvent::AccessKitActionRequest(event)));
                }
            }
        }
        self.settle(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
        // (`Destroyed` comes for a window that is gone already.)
        if matches!(event, WindowEvent::Destroyed) {
            return;
        }
        if let Some(i) = self.live.iter().position(|w| w.window == Some(window)) {
            self.give(event_loop, i, |app| app.window_event(event_loop, window, event));
        }
        self.settle(event_loop);
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, device: DeviceId, event: DeviceEvent) {
        self.give_all(event_loop, |app| app.device_event(event_loop, device, event.clone()));
        self.settle(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.give_all(event_loop, |app| app.about_to_wait(event_loop));
        self.settle(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.give_all(event_loop, |app| app.memory_warning(event_loop));
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(last) = &mut self.last {
            last.now(self.shared.layout(), Instant::now());
            last.flush();
        }
        for Live { mut app, .. } in self.live.drain(..) {
            let _ = panics::caught(move || app.exiting(event_loop));
        }
    }
}

/// A window that says what became of another one.
struct Trouble {
    menu_bar: MenuBar,
    seat: Seat,
    request: Request,
    title: String,
    why: String,
}

impl eframe::App for Trouble {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().focused) == Some(true) && !self.seat.is_front() {
            self.seat.focused();
        }
        if self.seat.is_front() {
            self.menu_bar.keep_installed();
        }
        let quit = self.menu_bar.poll().iter().any(|c| matches!(c, MenuCommand::Quit)) | self.seat.take_quit_wanted();
        // (Nothing here is worth asking about.)
        if self.seat.turn().is_some() || (quit && !self.seat.quit_elsewhere()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(20.0);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.heading(&self.title);
            ui.add_space(6.0);
            ui.label(format!("Folder: {}", self.request.folder.display()));
            ui.add_space(6.0);
            let why = egui::RichText::new(&self.why).monospace();
            let height = (ui.available_height() - 44.0).max(40.0);
            egui::ScrollArea::vertical().max_height(height).auto_shrink(false).show(ui, |ui| {
                ui.add(egui::Label::new(why).selectable(true));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Open the folder again").clicked() {
                    if let Err(e) = self.seat.open(self.request.clone()) {
                        self.why = e;
                    } else {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                if ui.button("Close").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }
}

/// Panics on the windows' thread: what they said, and catching them.
mod panics {
    use std::cell::RefCell;

    thread_local!(static LAST: RefCell<Option<String>> = const { RefCell::new(None) });

    /// Keep what a panic says (it is printed as before too).
    pub fn remember() {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let text = info.payload_as_str().unwrap_or("(no message)");
            let place = info.location().map(|l| format!("\n{}:{}", l.file(), l.line())).unwrap_or_default();
            let _ = LAST.try_with(|last| {
                if let Ok(mut last) = last.try_borrow_mut() {
                    *last = Some(format!("{text}{place}"));
                }
            });
            print(info);
        }));
    }

    /// Run `f`; `Err` with what it said when it panics.
    pub fn caught(f: impl FnOnce()) -> Result<(), String> {
        // (What it leaves half done is dropped with the window; what the windows share, they
        // lock without minding a panic.)
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
            .map_err(|_| LAST.with(|last| last.borrow_mut().take()).unwrap_or_else(|| "(no message)".into()))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_panic_is_caught_with_its_words() {
            super::remember();
            assert_eq!(super::caught(|| {}), Ok(()));
            let why = super::caught(|| panic!("a panic (expected in this test)")).unwrap_err();
            assert!(why.starts_with("a panic (expected in this test)\n") && why.contains("host.rs:"), "{why}");
        }
    }
}

/// What macOS asks the app's delegate. That is winit's, which has no answer to these, so methods
/// are added to its class: Dock › Quit and logging out would end the app at once, whatever runs
/// in it; folders and files opened with Eshvi-n would be refused; and the Dock's menu.
#[cfg(target_os = "macos")]
mod delegate {
    use std::cell::RefCell;
    use std::ffi::CStr;
    use std::path::PathBuf;

    use objc2::ffi::class_addMethod;
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{msg_send, sel, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSArray, NSURL};

    use crate::join::{Asked, Door};
    use crate::open_windows::Shared;

    thread_local!(static WINDOWS: RefCell<Option<(Shared, Door)>> = const { RefCell::new(None) });

    const CANCEL: usize = 0;
    const NOW: usize = 1;

    /// Ask as ⌘Q does when something would be lost. (Then the quit is cancelled, and goes on once
    /// the windows have closed.)
    unsafe extern "C-unwind" fn should_terminate(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject) -> usize {
        WINDOWS.with(|w| match &*w.borrow() {
            Some((windows, _)) if windows.would_lose() => {
                windows.want_quit();
                if let Some(mtm) = MainThreadMarker::new() {
                    NSApplication::sharedApplication(mtm).activate();
                }
                CANCEL
            }
            _ => NOW,
        })
    }

    unsafe extern "C-unwind" fn open_urls(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject, urls: *mut NSArray<NSURL>) {
        // SAFETY: AppKit passes an array of URLs, alive for the call.
        let Some(urls) = (unsafe { urls.as_ref() }) else { return };
        let paths: Vec<PathBuf> = urls.iter().filter(|u| u.isFileURL()).filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())).collect();
        WINDOWS.with(|w| {
            if let (Some((_, door)), false) = (&*w.borrow(), paths.is_empty()) {
                door.ask(Asked::Paths(paths));
            }
        });
    }

    unsafe extern "C-unwind" fn dock_menu(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject) -> *mut AnyObject {
        WINDOWS.with(|w| w.borrow().as_ref().map_or(std::ptr::null_mut(), |(_, door)| crate::menu::dock_menu(door).cast()))
    }

    /// Before the event loop runs: what Eshvi-n was started with is opened as it starts.
    pub fn extend(shared: &Shared, door: &Door) {
        WINDOWS.with(|w| *w.borrow_mut() = Some((shared.clone(), door.clone())));
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        // SAFETY: `delegate` takes nothing and returns an object or nil.
        let delegate: Option<objc2::rc::Retained<AnyObject>> = unsafe { msg_send![&app, delegate] };
        let Some(delegate) = delegate else {
            log::warn!("no app delegate: opening from the Finder and the Dock's Quit aren't handled");
            return;
        };
        let class: *const objc2::runtime::AnyClass = delegate.class();
        type One<R> = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> R;
        type Two = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut NSArray<NSURL>);
        // SAFETY: the functions have the signatures that their type strings say
        // (`NSApplicationTerminateReply` is an NSUInteger); they are added, never replaced. The
        // delegate is set again (it is the same one) for AppKit to see what it answers now.
        unsafe {
            let methods: [(Sel, Imp, &CStr); 3] = [
                (sel!(applicationShouldTerminate:), std::mem::transmute::<One<usize>, Imp>(should_terminate), c"Q@:@"),
                (sel!(application:openURLs:), std::mem::transmute::<Two, Imp>(open_urls), c"v@:@@"),
                (sel!(applicationDockMenu:), std::mem::transmute::<One<*mut AnyObject>, Imp>(dock_menu), c"@@:@"),
            ];
            for (name, imp, types) in methods {
                if !class_addMethod(class.cast_mut(), name, imp, types.as_ptr()).as_bool() {
                    log::warn!("winit's delegate answers {name:?} itself");
                }
            }
            let _: () = msg_send![&app, setDelegate: &*delegate];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// eframe puts this one in the Dock, and egui's logo if there is none.
    #[test]
    fn the_dock_gets_the_apps_icon() {
        let icon = options(Slot::default()).viewport.icon.expect("an icon");
        assert_eq!(*icon, crate::icon().unwrap());
    }

    #[test]
    fn the_loop_wakes_for_the_first_window_that_wants_it() {
        let now = Instant::now();
        let at = |ms| ControlFlow::WaitUntil(now + Duration::from_millis(ms));
        let of = |wakes: &[ControlFlow]| earliest(wakes.iter().copied());
        assert_eq!(of(&[]), ControlFlow::Wait);
        assert_eq!(of(&[ControlFlow::Wait, at(50), at(20), ControlFlow::Wait]), at(20));
        assert_eq!(of(&[at(50), ControlFlow::Poll, at(20)]), ControlFlow::Poll);
    }
}
