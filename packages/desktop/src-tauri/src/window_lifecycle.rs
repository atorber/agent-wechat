//! Coordinates closing and re-showing the main desktop window.
//!
//! On macOS, calling `window.hide()` (`[NSWindow orderOut:]`) while the window
//! is in native Full Screen hides the window inside its fullscreen Space without
//! leaving that Space, leaving a black screen. This module tracks AppKit's
//! fullscreen transition notifications so closing in fullscreen exits
//! fullscreen first and defers `hide()` until after `tao` finishes restoring
//! the window style and zoom state on the main queue.

#[cfg(any(target_os = "macos", test))]
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use block2::RcBlock;
#[cfg(target_os = "macos")]
use objc2::{msg_send, runtime::AnyObject};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue, NSString};
#[cfg(target_os = "macos")]
use std::{
    ptr::NonNull,
    sync::{Mutex, Once},
};
use tauri::Manager;

/// `NSWindowStyleMaskFullScreen` (1 << 14).
#[cfg(target_os = "macos")]
const NS_WINDOW_STYLE_MASK_FULL_SCREEN: usize = 1 << 14;

/// How long a pending fullscreen exit may go without `WillExit` before a later
/// close request sends a fresh exit toggle.
#[cfg(any(target_os = "macos", test))]
const STALE_EXIT_RETRY: Duration = Duration::from_secs(2);

#[cfg(target_os = "macos")]
static INSTALL: Once = Once::new();
#[cfg(target_os = "macos")]
static STATE: Mutex<CloseCoordinator> = Mutex::new(CloseCoordinator::new());

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullscreenPhase {
    Normal,
    Entering,
    FullScreen,
    Exiting,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseAction {
    HideNow,
    ExitFullScreen(u64),
    WaitForExit,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug)]
struct PendingHide {
    token: u64,
    requested_at: Instant,
}

#[cfg(any(target_os = "macos", test))]
struct CloseCoordinator {
    phase: FullscreenPhase,
    pending_hide: Option<PendingHide>,
    next_token: u64,
}

#[cfg(any(target_os = "macos", test))]
impl CloseCoordinator {
    const fn new() -> Self {
        Self {
            phase: FullscreenPhase::Normal,
            pending_hide: None,
            next_token: 0,
        }
    }

    fn alloc_token(&mut self) -> u64 {
        self.next_token = self.next_token.wrapping_add(1);
        self.next_token
    }

    fn on_will_enter_fullscreen(&mut self) {
        if self.phase == FullscreenPhase::Normal {
            self.pending_hide = None;
        }
        self.phase = FullscreenPhase::Entering;
    }

    fn on_did_enter_fullscreen(&mut self) {
        self.phase = FullscreenPhase::FullScreen;
    }

    fn on_will_exit_fullscreen(&mut self) {
        self.phase = FullscreenPhase::Exiting;
    }

    fn on_did_exit_fullscreen(&mut self) -> Option<u64> {
        self.phase = FullscreenPhase::Normal;
        self.pending_hide.map(|pending| pending.token)
    }

    fn on_close_requested(&mut self, is_fullscreen: bool, now: Instant) -> CloseAction {
        if self.phase == FullscreenPhase::Normal && !is_fullscreen {
            self.pending_hide = None;
            return CloseAction::HideNow;
        }
        if self.phase == FullscreenPhase::Exiting {
            if self.pending_hide.is_none() {
                let token = self.alloc_token();
                self.pending_hide = Some(PendingHide {
                    token,
                    requested_at: now,
                });
            }
            return CloseAction::WaitForExit;
        }
        if !is_fullscreen {
            // Entering fullscreen failed without firing an exit notification.
            self.phase = FullscreenPhase::Normal;
            self.pending_hide = None;
            return CloseAction::HideNow;
        }
        if let Some(pending) = self.pending_hide {
            if now.saturating_duration_since(pending.requested_at) < STALE_EXIT_RETRY {
                return CloseAction::WaitForExit;
            }
        }
        let token = self.alloc_token();
        self.pending_hide = Some(PendingHide {
            token,
            requested_at: now,
        });
        CloseAction::ExitFullScreen(token)
    }

    fn cancel_pending_hide(&mut self) {
        self.pending_hide = None;
    }

    fn revert_exit_request(&mut self, token: u64) {
        if self
            .pending_hide
            .is_some_and(|pending| pending.token == token)
        {
            self.pending_hide = None;
        }
    }

    fn complete_deferred_hide(&mut self, token: u64, is_fullscreen: bool) -> bool {
        if self
            .pending_hide
            .is_some_and(|pending| pending.token == token)
        {
            self.pending_hide = None;
            self.phase == FullscreenPhase::Normal && !is_fullscreen
        } else {
            false
        }
    }
}

#[cfg(target_os = "macos")]
fn lock_state() -> std::sync::MutexGuard<'static, CloseCoordinator> {
    STATE.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(target_os = "macos")]
fn ns_window_ptr_is_fullscreen(ptr: *mut std::ffi::c_void) -> bool {
    if ptr.is_null() {
        return false;
    }
    // SAFETY: Tauri supplies a live `NSWindow*` for the window; `styleMask` is
    // read on the main thread from window callbacks and main-queue blocks.
    let Some(ns_window) = (unsafe { (ptr as *mut AnyObject).as_ref() }) else {
        return false;
    };
    let mask: usize = unsafe { msg_send![ns_window, styleMask] };
    (mask & NS_WINDOW_STYLE_MASK_FULL_SCREEN) != 0
}

#[cfg(target_os = "macos")]
fn is_window_fullscreen(window: &tauri::Window) -> bool {
    window.is_fullscreen().unwrap_or(false)
        || window
            .ns_window()
            .ok()
            .is_some_and(ns_window_ptr_is_fullscreen)
}

#[cfg(target_os = "macos")]
fn request_fullscreen_exit(window: &tauri::Window) -> bool {
    if window.is_fullscreen().unwrap_or(false) && window.set_fullscreen(false).is_ok() {
        return true;
    }
    if let Ok(ptr) = window.ns_window() {
        if ns_window_ptr_is_fullscreen(ptr) {
            // SAFETY: Tauri supplies a live `NSWindow*`; `toggleFullScreen:` is
            // invoked on the main thread inside `CloseRequested`.
            if let Some(ns_window) = unsafe { (ptr as *mut AnyObject).as_ref() } {
                let _: () = unsafe { msg_send![ns_window, toggleFullScreen: None::<&AnyObject>] };
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn finish_deferred_hide(app: &tauri::AppHandle, token: u64) {
    let Some(window) = app.get_webview_window("main") else {
        lock_state().revert_exit_request(token);
        return;
    };
    let still_fullscreen = window.is_fullscreen().unwrap_or(false)
        || window
            .ns_window()
            .ok()
            .is_some_and(ns_window_ptr_is_fullscreen);
    let should_hide = lock_state().complete_deferred_hide(token, still_fullscreen);
    if should_hide {
        let _ = window.hide();
        crate::notifications::set_window_focused(app, false);
    }
}

/// Registers AppKit fullscreen lifecycle observers for the main window on macOS.
#[cfg(target_os = "macos")]
pub fn install(app: &tauri::AppHandle) {
    INSTALL.call_once(|| {
        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        let Ok(ptr) = window.ns_window() else {
            return;
        };
        if ptr.is_null() {
            return;
        }
        // SAFETY: `ns_window` points to the live main `NSWindow` owned by Tauri
        // for the app's lifetime; observers are registered synchronously on the
        // main thread during `setup` with `queue: None` so transitions remain
        // ordered with AppKit notifications.
        let Some(ns_window) = (unsafe { (ptr as *mut AnyObject).as_ref() }) else {
            return;
        };
        let center = NSNotificationCenter::defaultCenter();

        let register = |name: &str, block: RcBlock<dyn Fn(NonNull<NSNotification>)>| {
            let ns_name = NSString::from_str(name);
            let token = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(&ns_name),
                    Some(ns_window),
                    None,
                    &block,
                )
            };
            // Observers live for the process lifetime, matching `macos_notifications`.
            std::mem::forget(token);
        };

        register(
            "NSWindowWillEnterFullScreenNotification",
            RcBlock::new(|_: NonNull<NSNotification>| {
                lock_state().on_will_enter_fullscreen();
            }),
        );
        register(
            "NSWindowDidEnterFullScreenNotification",
            RcBlock::new(|_: NonNull<NSNotification>| {
                lock_state().on_did_enter_fullscreen();
            }),
        );
        register(
            "NSWindowWillExitFullScreenNotification",
            RcBlock::new(|_: NonNull<NSNotification>| {
                lock_state().on_will_exit_fullscreen();
            }),
        );
        let app_handle = app.clone();
        register(
            "NSWindowDidExitFullScreenNotification",
            RcBlock::new(move |_: NonNull<NSNotification>| {
                let Some(token) = lock_state().on_did_exit_fullscreen() else {
                    return;
                };
                // Defer past tao's `set_style_mask_async` and `set_maximized_async`
                // blocks queued by `WindowDelegate::window_did_exit_fullscreen`.
                let app_for_block = app_handle.clone();
                let hide_block = RcBlock::new(move || {
                    finish_deferred_hide(&app_for_block, token);
                });
                unsafe {
                    NSOperationQueue::mainQueue().addOperationWithBlock(&hide_block);
                }
            }),
        );
    });
}

#[cfg(not(target_os = "macos"))]
pub fn install(_app: &tauri::AppHandle) {}

/// Hides the window on close, exiting macOS native fullscreen first when needed.
#[cfg(target_os = "macos")]
pub fn hide_on_close(window: &tauri::Window) {
    if window.label() != "main" {
        let _ = window.hide();
        crate::notifications::set_window_focused(window.app_handle(), false);
        return;
    }
    let is_fullscreen = is_window_fullscreen(window);
    let action = lock_state().on_close_requested(is_fullscreen, Instant::now());
    match action {
        CloseAction::HideNow => {
            let _ = window.hide();
            crate::notifications::set_window_focused(window.app_handle(), false);
        }
        CloseAction::ExitFullScreen(token) => {
            crate::notifications::set_window_focused(window.app_handle(), false);
            if !request_fullscreen_exit(window) {
                lock_state().revert_exit_request(token);
                if !is_window_fullscreen(window) {
                    let _ = window.hide();
                }
            }
        }
        CloseAction::WaitForExit => {
            crate::notifications::set_window_focused(window.app_handle(), false);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn hide_on_close(window: &tauri::Window) {
    let _ = window.hide();
    crate::notifications::set_window_focused(window.app_handle(), false);
}

/// Shows and focuses the main window, cancelling any deferred hide from close.
pub fn reveal_main_window(app: &tauri::AppHandle) {
    cancel_pending_hide();
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Cancels any pending deferred hide so the window stays visible.
#[cfg(target_os = "macos")]
pub fn cancel_pending_hide() {
    lock_state().cancel_pending_hide();
}

#[cfg(not(target_os = "macos"))]
pub fn cancel_pending_hide() {}

/// Cancels any pending deferred hide when code explicitly requests fullscreen.
pub fn on_fullscreen_requested(enabled: bool) {
    if enabled {
        cancel_pending_hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_window_hides_immediately() {
        let mut coordinator = CloseCoordinator::new();
        assert_eq!(
            coordinator.on_close_requested(false, Instant::now()),
            CloseAction::HideNow
        );
    }

    #[test]
    fn fullscreen_close_exits_deduplicates_and_hides_after_exit() {
        let mut coordinator = CloseCoordinator::new();
        let now = Instant::now();
        coordinator.on_will_enter_fullscreen();
        coordinator.on_did_enter_fullscreen();

        let CloseAction::ExitFullScreen(token) = coordinator.on_close_requested(true, now) else {
            panic!("expected ExitFullScreen");
        };
        assert_eq!(
            coordinator.on_close_requested(true, now + Duration::from_millis(100)),
            CloseAction::WaitForExit
        );

        coordinator.on_will_exit_fullscreen();
        assert_eq!(
            coordinator.on_close_requested(true, now + Duration::from_millis(200)),
            CloseAction::WaitForExit
        );
        assert_eq!(coordinator.on_did_exit_fullscreen(), Some(token));
        assert!(coordinator.complete_deferred_hide(token, false));
        assert!(!coordinator.complete_deferred_hide(token, false));
    }

    #[test]
    fn reopen_during_exit_or_before_deferred_block_cancels_hide() {
        let mut coordinator = CloseCoordinator::new();
        let now = Instant::now();
        coordinator.on_did_enter_fullscreen();

        let CloseAction::ExitFullScreen(token) = coordinator.on_close_requested(true, now) else {
            panic!("expected ExitFullScreen");
        };
        coordinator.on_will_exit_fullscreen();
        coordinator.cancel_pending_hide();
        assert_eq!(coordinator.on_did_exit_fullscreen(), None);
        assert!(!coordinator.complete_deferred_hide(token, false));

        let CloseAction::ExitFullScreen(second) =
            coordinator.on_close_requested(true, now + Duration::from_secs(1))
        else {
            panic!("expected ExitFullScreen");
        };
        coordinator.on_will_exit_fullscreen();
        assert_eq!(coordinator.on_did_exit_fullscreen(), Some(second));
        coordinator.cancel_pending_hide();
        assert!(!coordinator.complete_deferred_hide(second, false));
    }

    #[test]
    fn close_while_already_exiting_waits_without_double_toggle() {
        let mut coordinator = CloseCoordinator::new();
        coordinator.on_did_enter_fullscreen();
        coordinator.on_will_exit_fullscreen();

        assert_eq!(
            coordinator.on_close_requested(true, Instant::now()),
            CloseAction::WaitForExit
        );
        let token = coordinator
            .on_did_exit_fullscreen()
            .expect("expected pending hide token");
        assert!(coordinator.complete_deferred_hide(token, false));
    }

    #[test]
    fn close_during_entering_exits_after_entering_or_recovers_if_entry_failed() {
        let mut coordinator = CloseCoordinator::new();
        let now = Instant::now();
        coordinator.on_will_enter_fullscreen();

        let CloseAction::ExitFullScreen(token) = coordinator.on_close_requested(true, now) else {
            panic!("expected ExitFullScreen");
        };
        coordinator.on_did_enter_fullscreen();
        coordinator.on_will_exit_fullscreen();
        assert_eq!(coordinator.on_did_exit_fullscreen(), Some(token));
        assert!(coordinator.complete_deferred_hide(token, false));

        let mut failed = CloseCoordinator::new();
        failed.on_will_enter_fullscreen();
        assert_eq!(failed.on_close_requested(false, now), CloseAction::HideNow);
        assert_eq!(failed.phase, FullscreenPhase::Normal);
    }

    #[test]
    fn reentering_fullscreen_cancels_stale_deferred_hide() {
        let mut coordinator = CloseCoordinator::new();
        coordinator.on_did_enter_fullscreen();
        let CloseAction::ExitFullScreen(token) =
            coordinator.on_close_requested(true, Instant::now())
        else {
            panic!("expected ExitFullScreen");
        };
        coordinator.on_will_exit_fullscreen();
        assert_eq!(coordinator.on_did_exit_fullscreen(), Some(token));

        coordinator.on_will_enter_fullscreen();
        assert!(!coordinator.complete_deferred_hide(token, false));
    }

    #[test]
    fn stale_exit_retries_with_fresh_token_and_invalidates_old_one() {
        let mut coordinator = CloseCoordinator::new();
        let start = Instant::now();
        coordinator.on_did_enter_fullscreen();

        let CloseAction::ExitFullScreen(first) = coordinator.on_close_requested(true, start) else {
            panic!("expected ExitFullScreen");
        };
        assert_eq!(
            coordinator
                .on_close_requested(true, start + STALE_EXIT_RETRY - Duration::from_millis(1)),
            CloseAction::WaitForExit
        );
        let CloseAction::ExitFullScreen(second) =
            coordinator.on_close_requested(true, start + STALE_EXIT_RETRY)
        else {
            panic!("expected fresh ExitFullScreen");
        };
        assert_ne!(first, second);
        coordinator.revert_exit_request(first);
        assert_eq!(coordinator.on_did_exit_fullscreen(), Some(second));
        assert!(coordinator.complete_deferred_hide(second, false));
    }

    #[test]
    fn complete_deferred_hide_refuses_when_still_fullscreen() {
        let mut coordinator = CloseCoordinator::new();
        coordinator.on_did_enter_fullscreen();
        let CloseAction::ExitFullScreen(token) =
            coordinator.on_close_requested(true, Instant::now())
        else {
            panic!("expected ExitFullScreen");
        };
        coordinator.on_will_exit_fullscreen();
        assert_eq!(coordinator.on_did_exit_fullscreen(), Some(token));
        assert!(!coordinator.complete_deferred_hide(token, true));
    }
}
