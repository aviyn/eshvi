//! What only the system knows or does.

use egui::Pos2;
use raw_window_handle::HasWindowHandle;

/// Show a file or folder in Finder or Explorer (or open its folder
/// elsewhere).
pub fn reveal_in_file_manager(path: &std::path::Path) {
    let result = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg("-R").arg(path).spawn()
    } else if cfg!(windows) {
        let mut select = std::ffi::OsString::from("/select,");
        select.push(path);
        std::process::Command::new("explorer").arg(select).spawn()
    } else {
        let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        std::process::Command::new("xdg-open").arg(dir).spawn()
    };
    if let Err(e) = result {
        log::warn!("reveal {}: {e}", path.display());
    }
}

/// Where the pointer is while files are dragged over the window, which nothing tells.
#[cfg(target_os = "macos")]
pub fn drag_position(ctx: &egui::Context, window: &impl HasWindowHandle) -> Option<Pos2> {
    use objc2_app_kit::NSView;
    use raw_window_handle::RawWindowHandle;
    let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|h| h.as_raw()) else { return None };
    // SAFETY: the window's content view, alive for this frame, on the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let window = view.window()?;
    let height = window.contentView()?.frame().size.height;
    // In the window's coordinates, from its bottom as AppKit counts.
    let at = window.mouseLocationOutsideOfEventStream();
    let zoom = ctx.zoom_factor();
    Some(Pos2::new(at.x as f32 / zoom, (height - at.y) as f32 / zoom))
}

#[cfg(not(target_os = "macos"))]
pub fn drag_position(ctx: &egui::Context, _window: &impl HasWindowHandle) -> Option<Pos2> {
    ctx.pointer_hover_pos()
}
