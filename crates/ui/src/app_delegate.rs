//! What macOS asks the app's delegate. That is winit's, which has no answer to these, so methods
//! are added to its class: Dock › Quit and logging out would end the app at once, whatever runs
//! in it; folders and files opened with the app would be refused; and the Dock's menu.

use std::path::PathBuf;

/// The app's answers, on the main thread.
pub struct Answers {
    /// Whether it can end at once. If not, the app sees to it: it asks as ⌘Q does, and quits
    /// once that is answered.
    pub may_end: Box<dyn Fn() -> bool>,
    /// These were dropped on its icon, or opened with it.
    pub open: Box<dyn Fn(Vec<PathBuf>)>,
    /// An `NSMenu`, or null; `None`: the Dock's menu has nothing of the app's own.
    pub dock_menu: Option<Box<dyn Fn() -> *mut std::ffi::c_void>>,
}

/// Before the event loop runs: what the app was started with is opened as it starts.
#[cfg(not(target_os = "macos"))]
pub fn extend(_answers: Answers) {}

#[cfg(target_os = "macos")]
pub use mac::extend;

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::ffi::CStr;
    use std::path::PathBuf;

    use objc2::ffi::class_addMethod;
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{msg_send, sel, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSArray, NSURL};

    use super::Answers;

    thread_local!(static ANSWERS: RefCell<Option<Answers>> = const { RefCell::new(None) });

    const CANCEL: usize = 0;
    const NOW: usize = 1;

    unsafe extern "C-unwind" fn should_terminate(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject) -> usize {
        ANSWERS.with(|a| match &*a.borrow() {
            Some(answers) if !(answers.may_end)() => {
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
        ANSWERS.with(|a| {
            if let (Some(answers), false) = (&*a.borrow(), paths.is_empty()) {
                (answers.open)(paths);
            }
        });
    }

    unsafe extern "C-unwind" fn dock_menu(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject) -> *mut AnyObject {
        ANSWERS.with(|a| a.borrow().as_ref().and_then(|a| a.dock_menu.as_ref()).map_or(std::ptr::null_mut(), |menu| menu().cast()))
    }

    pub fn extend(answers: Answers) {
        let has_menu = answers.dock_menu.is_some();
        ANSWERS.with(|a| *a.borrow_mut() = Some(answers));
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
            for (name, imp, types) in methods.into_iter().take(if has_menu { 3 } else { 2 }) {
                if !class_addMethod(class.cast_mut(), name, imp, types.as_ptr()).as_bool() {
                    log::warn!("winit's delegate answers {name:?} itself");
                }
            }
            let _: () = msg_send![&app, setDelegate: &*delegate];
        }
    }
}
