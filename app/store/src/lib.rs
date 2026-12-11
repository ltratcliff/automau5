//! The "Pro" in-app purchase for the store builds of the automau5 app.
//!
//! - **Microsoft Store:** a durable add-on, found by its in-app offer token
//!   (the "Product ID" you type when creating the add-on in Partner Center).
//!   Windows keeps the license, so every check asks the Store.
//! - **Mac App Store:** a non-consumable in-app purchase, found by its product
//!   ID in App Store Connect. Uses StoreKit 1 (Objective-C), the only StoreKit
//!   reachable without a Swift bridge. A completed purchase or restore is
//!   remembered in a file in the app's data folder.
//!
//! Other platforms get a stub that reports purchases as unavailable.
//!
//! All `Store` methods block until the store answers, so call them from a
//! worker thread, never the UI thread: they hop to the UI thread themselves
//! (through [`Config::run_on_main`]) when the platform needs it.

use std::path::PathBuf;
use std::sync::Arc;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "unsupported.rs"]
mod platform;

/// Runs a closure on the app's UI thread, without waiting for it.
pub type RunOnMain = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;
/// Called with the new state when the unlock changes outside a
/// [`Store::purchase`] or [`Store::restore`] call: a purchase finished in the
/// background, an Ask to Buy approval came through, or a refund revoked it.
pub type OnChange = Arc<dyn Fn(bool) + Send + Sync>;

pub struct Config {
    /// Windows: the add-on's in-app offer token. macOS: the product ID.
    pub product_id: String,
    /// macOS: where to remember the unlock. Unused elsewhere.
    pub data_dir: PathBuf,
    /// Windows: the main window's HWND, which owns the purchase dialog.
    /// Unused elsewhere.
    pub window: usize,
    pub run_on_main: RunOnMain,
    pub on_change: OnChange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub unlocked: bool,
    /// The localized price, e.g. "$4.99", when the store reported one.
    pub price: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purchase {
    /// Bought now, or already owned.
    Unlocked,
    /// The user closed the purchase dialog.
    Cancelled,
    /// Waiting on someone else, e.g. a parent approving Ask to Buy. The
    /// unlock arrives later through [`Config::on_change`].
    Pending,
}

pub struct Store(platform::Store);

impl Store {
    /// Sets up the store connection. On macOS this also starts listening for
    /// transactions, which must happen early so interrupted purchases finish.
    pub fn new(config: Config) -> Store {
        Store(platform::Store::new(config))
    }

    /// Whether Pro is unlocked, plus its price if it isn't.
    pub fn status(&self) -> Result<Status, String> {
        self.0.status()
    }

    /// Shows the store's purchase dialog and waits for the outcome.
    pub fn purchase(&self) -> Result<Purchase, String> {
        self.0.purchase()
    }

    /// Asks the store for past purchases and returns whether Pro is unlocked.
    /// On macOS this may ask the user to sign in.
    pub fn restore(&self) -> Result<bool, String> {
        self.0.restore()
    }
}
