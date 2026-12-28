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

use crate::join::{Asked, Door, Ticket};
use crate::last_windows::{LastWindows, Place};
use crate::open_windows::{No, On, Seat, Shared, Task};
use crate::Request;

/// The app: what its windows are.
pub trait App: 'static {
    type Request: Request;
    /// A request with what is read for it before there is a window (settings that say how that
    /// looks).
    type Ready: 'static;

    /// Its name, as people read it.
    fn name(&self) -> &'static str;
    /// The Dock's too. (An empty one leaves the bundle's there.)
    fn icon(&self) -> egui::IconData;
    fn ready(&self, request: Self::Request) -> Self::Ready;
    /// How the OS window looks. Its place, title and icon are given.
    fn dress(&self, viewport: egui::ViewportBuilder, ready: &Self::Ready) -> egui::ViewportBuilder;
    fn window(&self, cc: &eframe::CreationContext<'_>, ready: Self::Ready, seat: Seat<Self::Request>) -> Box<dyn eframe::App>;
    /// The menu bar of a window that only says something: called each frame with whether that is
    /// in front, it returns whether Quit was chosen.
    fn menu(&self, ctx: &egui::Context, window: No) -> Box<dyn FnMut(bool) -> bool>;
}

/// How many windows can be opened until the app is started again. (One not yet opened is a few
/// hundred bytes: no window, no graphics.)
const SPARES: usize = 256;

/// What a spare becomes.
enum What<A: App> {
    Window { request: A::Request, ready: A::Ready },
    /// Says that the window of `request` is gone, and why; opens it again if asked to.
    Trouble { request: A::Request, title: String, why: String },
}

/// Filled in when the spare is opened, for the closures made with it.
type Slot<A> = Rc<RefCell<Option<What<A>>>>;

/// The window a spare became, as its creator says.
type Born = Rc<RefCell<Option<(No, Option<WindowId>)>>>;

struct Spare<A: App> {
    app: EframeWinitApplication<'static>,
    slot: Slot<A>,
    born: Born,
}

struct Live<R> {
    no: No,
    window: Option<WindowId>,
    app: EframeWinitApplication<'static>,
    /// When it wants to be woken.
    wake: ControlFlow,
    request: R,
    /// It only says that a window is gone.
    trouble: bool,
    /// The start that asked for it and waits for it (dropped with the window, which tells it).
    ticket: Option<Ticket>,
}

/// Repaint requests with the window they are from.
type Repaints = Arc<Mutex<Vec<(No, egui::ViewportId, Instant, u64)>>>;

struct Host<A: App> {
    app: Rc<A>,
    spares: Vec<Spare<A>>,
    live: Vec<Live<A::Request>>,
    shared: Shared<A::Request>,
    repaints: Repaints,
    first: Option<A::Request>,
    /// What new windows are like that come from outside.
    plain: A::Request,
    door: Door<A::Request>,
    /// Where the open windows are noted for the next start; `None`: they aren't.
    last: Option<LastWindows>,
    /// Open those of the last time instead of `first`.
    again: bool,
}

/// Run `app`, beginning with a window for `first`, until the last one closes. `door` has what is
/// asked for from outside. `last` is to note the windows in, and `again`: open those of the last
/// time instead, if there are any.
pub fn run<A: App>(app: A, first: A::Request, door: Door<A::Request>, last: Option<LastWindows>, again: bool) -> anyhow::Result<()> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    panics::remember();
    let app = Rc::new(app);
    let shared = Shared::default();
    let repaints = Repaints::default();
    let spares: Vec<Spare<A>> = (0..SPARES).map(|_| spare(&app, &event_loop, &shared, &repaints)).collect();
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
    listen(&shared, &door);
    let plain = first.clone().at(Place { size: crate::open_windows::SIZE, pos: None, fullscreen: false });
    let mut host = Host { app, spares, live: Vec::new(), shared, repaints, first: Some(first), plain, door, last, again };
    event_loop.run_app(&mut host)?;
    Ok(())
}

fn spare<A: App>(app: &Rc<A>, event_loop: &EventLoop<UserEvent>, shared: &Shared<A::Request>, repaints: &Repaints) -> Spare<A> {
    let (slot, born) = (Slot::<A>::default(), Born::default());
    let options = options(app.clone(), slot.clone());
    let name = app.name();
    let creator = {
        let (app, slot, born, shared, repaints) = (app.clone(), slot.clone(), born.clone(), shared.clone(), repaints.clone());
        let proxy = Mutex::new(event_loop.create_proxy());
        move |cc: &eframe::CreationContext<'_>| -> Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
            let what = slot.take().ok_or("a window that nobody asked for")?;
            let request = match &what {
                What::Window { request, .. } | What::Trouble { request, .. } => request.clone(),
            };
            let on = match &what {
                What::Trouble { .. } => On::Nothing,
                What::Window { .. } => request.on(),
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
                What::Window { ready, request } => {
                    if request.place().fullscreen {
                        // (Not as it is made: it would be made as large as the screen, and go back to that.)
                        seat.fill();
                    }
                    app.window(cc, ready, seat)
                }
                What::Trouble { request, title, why } => Box::new(Trouble { menu: app.menu(&cc.egui_ctx, seat.no()), seat, request, title, why }),
            })
        }
    };
    Spare { app: eframe::create_native(name, options, Box::new(creator), event_loop), slot, born }
}

/// A spare's, whose window will look as what is in `slot` by then says.
fn options<A: App>(app: Rc<A>, slot: Slot<A>) -> eframe::NativeOptions {
    // (The Dock's icon: eframe takes it from here, not from the window as built below, and
    // puts egui's own there without one.)
    let viewport = with_icon(&*app, egui::ViewportBuilder::default());
    eframe::NativeOptions {
        window_builder: Some(Box::new(move |viewport| match &*slot.borrow() {
            Some(what) => dress(&*app, viewport, what),
            None => viewport,
        })),
        viewport,
        ..Default::default()
    }
}

/// With the app's icon (read once: there are many spares).
fn with_icon(app: &impl App, viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
    thread_local!(static ICON: std::cell::OnceCell<Arc<egui::IconData>> = const { std::cell::OnceCell::new() });
    viewport.with_icon(ICON.with(|icon| icon.get_or_init(|| Arc::new(app.icon())).clone()))
}

/// The OS window's looks.
fn dress<A: App>(app: &A, viewport: egui::ViewportBuilder, what: &What<A>) -> egui::ViewportBuilder {
    let viewport = with_icon(app, viewport).with_title(app.name());
    let (viewport, request) = match what {
        What::Window { request, ready } => (app.dress(viewport.with_inner_size(request.place().size), ready), request),
        What::Trouble { request, .. } => (viewport.with_inner_size([520.0, 240.0]), request),
    };
    match request.place().pos {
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

impl<A: App> Host<A> {
    /// Make a spare the window of `what`, which `ticket`'s caller waits for.
    fn open(&mut self, event_loop: &ActiveEventLoop, what: What<A>, ticket: Option<Ticket>) {
        let Some(Spare { mut app, slot, born }) = self.spares.pop() else {
            log::error!("no more windows can be opened");
            return;
        };
        self.shared.set_spares(self.spares.len());
        let (request, trouble) = match &what {
            What::Window { request, .. } => (request.clone(), false),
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

    fn open_window(&mut self, event_loop: &ActiveEventLoop, request: A::Request, ticket: Option<Ticket>) {
        let ready = self.app.ready(request.clone());
        self.open(event_loop, What::Window { request, ready }, ticket);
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
            self.open_window(event_loop, self.plain.clone().on_folder(w.folder.clone()).at(place), None);
        }
        self.shared.all_opened();
        !windows.is_empty()
    }

    /// Something asked for from outside the windows.
    fn asked(&mut self, event_loop: &ActiveEventLoop, asked: Asked<A::Request>) {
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
                    let place = message.request.place();
                    let pos = place.pos.or_else(|| self.shared.beside_front());
                    self.open_window(event_loop, message.request.at(Place { pos, ..place }), Some(ticket));
                    self.shared.show_front();
                }
            }
            Asked::NewWindow => {
                self.shared.give(Task::NewWindow);
            }
            Asked::Paths(paths) => {
                let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_dir());
                for folder in folders {
                    let place = Place { pos: self.shared.beside_front(), ..self.plain.place() };
                    let request = self.plain.clone().at(place).on_folder(folder);
                    if !self.shared.show_folder(&request) {
                        self.open_window(event_loop, request, None);
                    }
                }
                let homeless: Vec<_> = files.into_iter().filter(|f| !self.shared.give(Task::OpenFile(f.clone()))).collect();
                if !homeless.is_empty() {
                    self.open_window(event_loop, self.plain.clone().on_files(&homeless), None);
                }
            }
        }
    }

    /// A window is gone: say so in one that takes its place (not for one that says so itself).
    fn tell(&mut self, event_loop: &ActiveEventLoop, trouble: bool, request: A::Request, ticket: Option<Ticket>, title: &str, why: String) {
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
            self.open_window(event_loop, request, None);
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

impl<A: App> ApplicationHandler<UserEvent> for Host<A> {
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
                if matches!(request.on(), On::Files(_)) || (!opened && !self.open_last(event_loop)) {
                    self.open_window(event_loop, request, None);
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
struct Trouble<R: Request> {
    menu: Box<dyn FnMut(bool) -> bool>,
    seat: Seat<R>,
    request: R,
    title: String,
    why: String,
}

impl<R: Request> eframe::App for Trouble<R> {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().focused) == Some(true) && !self.seat.is_front() {
            self.seat.focused();
        }
        let quit = (self.menu)(self.seat.is_front()) | self.seat.take_quit_wanted();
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
            if let On::Folder(folder) | On::Files(folder) = self.request.on() {
                ui.label(format!("Folder: {}", folder.display()));
                ui.add_space(6.0);
            }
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
            assert!(why.starts_with("a panic (expected in this test)\n") && why.contains("run.rs:"), "{why}");
        }
    }
}

/// What macOS asks of the app is for the windows.
#[cfg(target_os = "macos")]
fn listen<R: Request>(shared: &Shared<R>, door: &Door<R>) {
    let (windows, opens, menu) = (shared.clone(), door.clone(), door.clone());
    ui::app_delegate::extend(ui::app_delegate::Answers {
        // (With something to lose the quit is cancelled, and goes on once the windows have closed.)
        may_end: Box::new(move || {
            let loses = windows.would_lose();
            if loses {
                windows.want_quit();
            }
            !loses
        }),
        open: Box::new(move |paths| opens.ask(Asked::Paths(paths))),
        dock_menu: Some(Box::new(move || {
            let door = menu.clone();
            crate::menus::dock_menu(move || door.ask(Asked::NewWindow))
        })),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{request, Req};
    use std::time::Duration;

    struct Test;

    impl App for Test {
        type Request = Req;
        type Ready = ();
        fn name(&self) -> &'static str {
            "Test"
        }
        fn icon(&self) -> egui::IconData {
            egui::IconData { rgba: vec![7; 4], width: 1, height: 1 }
        }
        fn ready(&self, _request: Req) {}
        fn dress(&self, viewport: egui::ViewportBuilder, _ready: &()) -> egui::ViewportBuilder {
            viewport.with_drag_and_drop(true)
        }
        fn window(&self, _cc: &eframe::CreationContext<'_>, _ready: (), _seat: Seat<Req>) -> Box<dyn eframe::App> {
            unreachable!()
        }
        fn menu(&self, _ctx: &egui::Context, _window: No) -> Box<dyn FnMut(bool) -> bool> {
            Box::new(|_| false)
        }
    }

    /// eframe puts this one in the Dock, and egui's logo if there is none.
    #[test]
    fn the_dock_gets_the_apps_icon() {
        let icon = options(Rc::new(Test), Slot::default()).viewport.icon.expect("an icon");
        assert_eq!(*icon, Test.icon());
    }

    #[test]
    fn a_window_opens_where_it_is_asked_for() {
        let place = Place { size: [500.0, 400.0], pos: Some([10.0, 20.0]), fullscreen: true };
        let window = dress(&Test, Default::default(), &What::Window { request: request("/a").at(place), ready: () });
        assert_eq!((window.inner_size, window.position, window.fullscreen), (Some([500.0, 400.0].into()), Some([10.0, 20.0].into()), None));
        assert_eq!((window.title.as_deref(), window.drag_and_drop), (Some("Test"), Some(true)));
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
