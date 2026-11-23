//! App windows (settings, module windows): created on demand, destroyed on
//! close so their memory returns (M6), centred on the monitor under the
//! mouse pointer. `TFL_WINDOW_POS=x,y` places a new window there without
//! focus (agent tests). Must not run on the main thread from a sync command
//! (deadlock on Windows): callers are async commands or worker threads.

use tauri::{
    AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

/// Label and page of a module's window.
pub fn module_window(module: &str) -> (String, String) {
    (
        format!("module-{module}"),
        format!("modules/{module}/window.html"),
    )
}

/// `TFL_WINDOW_POS=x,y`: place the window there, unfocused (agent tests).
fn test_position() -> Option<(i32, i32)> {
    let v = std::env::var("TFL_WINDOW_POS").ok()?;
    let (x, y) = v.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Centre of the monitor under the mouse pointer, for a window of `size`.
fn centered_on_pointer(
    app: &AppHandle,
    size: tauri::PhysicalSize<u32>,
) -> Option<PhysicalPosition<i32>> {
    let cursor = app.cursor_position().ok()?;
    let monitor = app
        .monitor_from_point(cursor.x, cursor.y)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let (pos, area) = (monitor.position(), monitor.size());
    Some(PhysicalPosition::new(
        pos.x + (area.width as i32 - size.width as i32) / 2,
        pos.y + (area.height as i32 - size.height as i32) / 2,
    ))
}

/// Show and focus the window `label`, or create it. Returns the window only
/// when it was created now (the caller attaches its close handler).
pub fn open(
    app: &AppHandle,
    label: &str,
    url: &str,
    title: &str,
    size: (f64, f64),
    min: (f64, f64),
) -> Option<WebviewWindow> {
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return None;
    }
    let test = test_position();
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(title)
        .inner_size(size.0, size.1)
        .min_inner_size(min.0, min.1);
    builder = match test {
        Some((x, y)) => builder.position(x as f64, y as f64).focused(false),
        None => builder.visible(false),
    };
    let w = match builder.build() {
        Ok(w) => w,
        Err(e) => {
            log::error!("window {label}: {e}");
            return None;
        }
    };
    if test.is_none() {
        if let Some(p) = w
            .outer_size()
            .ok()
            .and_then(|size| centered_on_pointer(app, size))
        {
            let _ = w.set_position(p);
        }
        let _ = w.show();
        let _ = w.set_focus();
    }
    Some(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_window_label_and_page() {
        assert_eq!(
            module_window("history"),
            (
                "module-history".to_string(),
                "modules/history/window.html".to_string()
            )
        );
    }
}
