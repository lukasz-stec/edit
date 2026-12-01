//! Files opened from Finder (double-click, Open With, dropping on the Dock icon).
//!
//! macOS doesn't pass them on the command line. It sends them to the application
//! delegate's `application:openURLs:`, which winit doesn't implement. Without it, macOS
//! says the app "cannot open files in the … format". A file that launches the app
//! arrives before `applicationDidFinishLaunching:`, which is before eframe creates our
//! App. So the method is added to NSObject, which winit's delegate inherits from, in
//! `install` before the event loop starts. The paths wait in a queue that the app takes
//! every frame.

use std::ffi::{c_char, CStr};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use objc2::runtime::{AnyObject, Sel};
use objc2::{class, msg_send, sel};

static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

extern "C" fn open_urls(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject, urls: *mut AnyObject) {
    if urls.is_null() {
        return;
    }
    let mut paths = vec![];
    unsafe {
        let n: usize = msg_send![urls, count];
        for i in 0..n {
            let url: *mut AnyObject = msg_send![urls, objectAtIndex: i];
            if url.is_null() {
                continue;
            }
            let s: *const c_char = msg_send![url, fileSystemRepresentation];
            if !s.is_null() {
                paths.push(PathBuf::from(CStr::from_ptr(s).to_string_lossy().into_owned()));
            }
        }
    }
    if let Ok(mut q) = OPENED.lock() {
        q.extend(paths);
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Call before the event loop starts.
pub fn install() {
    type OpenUrls = extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject);
    unsafe {
        let imp: unsafe extern "C" fn() = std::mem::transmute(open_urls as OpenUrls);
        let cls = class!(NSObject) as *const objc2::runtime::AnyClass as *mut objc2::ffi::objc_class;
        objc2::ffi::class_addMethod(cls, sel!(application:openURLs:).as_ptr(), Some(imp), c"v@:@@".as_ptr());
    }
}

/// Lets a file opened while the app runs wake it up.
pub fn set_context(ctx: &eframe::egui::Context) {
    let _ = CTX.set(ctx.clone());
}

/// Files opened from Finder since the last call.
pub fn take_opened() -> Vec<PathBuf> {
    OPENED.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}
