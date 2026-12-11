//! The Pro unlock. Store builds (the `store` feature) sell it as an in-app
//! purchase; every other build has it unlocked.
//!
//! Pro covers: specific keys for Type, intervals under a second, and the
//! safeguards (pause while locked, stop on low battery). Everything else is
//! free, including running until stopped, keep awake and the stop hotkey.

use automau5::{Action, JobConfig};
use serde::Serialize;
use tauri::AppHandle;

/// Sent with the new `ProStatus` whenever the unlock changes on its own
/// (a background purchase, an Ask to Buy approval, a refund).
#[cfg_attr(not(feature = "store"), allow(dead_code))]
pub const PRO_EVENT: &str = "pro-changed";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProStatus {
    pub unlocked: bool,
    /// Whether this build sells Pro (so the UI shows Unlock and Restore).
    pub store: bool,
    /// Localized price, when the store reported one.
    pub price: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(feature = "store"), allow(dead_code))]
pub enum PurchaseOutcome {
    Unlocked,
    Cancelled,
    Pending,
}

#[derive(Debug, Clone, Serialize)]
pub struct PurchaseResult {
    pub outcome: PurchaseOutcome,
    pub status: ProStatus,
}

/// Why `config` needs Pro, or `None` if the free tier covers it.
pub fn required_for(config: &JobConfig) -> Option<&'static str> {
    if !config.keys.is_empty() {
        Some("Specific keys need Automau5 Pro")
    } else if config.action != Action::KeepAwake && config.interval_ms < 1000 {
        Some("Intervals under 1 second need Automau5 Pro")
    } else if config.has_safeguards() {
        Some("Safeguards need Automau5 Pro")
    } else {
        None
    }
}

#[cfg(not(feature = "store"))]
mod imp {
    use super::*;

    const UNLOCKED: ProStatus = ProStatus {
        unlocked: true,
        store: false,
        price: None,
    };

    pub fn setup(_app: &tauri::App) {}

    pub fn is_unlocked(_app: &AppHandle) -> bool {
        true
    }

    pub async fn status(_app: AppHandle) -> Result<ProStatus, String> {
        Ok(UNLOCKED)
    }

    pub async fn purchase(_app: AppHandle) -> Result<PurchaseResult, String> {
        Ok(PurchaseResult {
            outcome: PurchaseOutcome::Unlocked,
            status: UNLOCKED,
        })
    }

    pub async fn restore(_app: AppHandle) -> Result<ProStatus, String> {
        Ok(UNLOCKED)
    }
}

#[cfg(feature = "store")]
mod imp {
    use super::*;
    use automau5_store::{Config, Purchase, Store};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tauri::{Emitter, Manager};

    /// The Microsoft Store add-on's Product ID (its in-app offer token), as
    /// typed when creating the add-on in Partner Center.
    #[cfg(windows)]
    fn product_id(_app: &tauri::App) -> String {
        "pro".into()
    }

    /// The Mac App Store in-app purchase's Product ID: the bundle id + ".pro",
    /// e.g. com.automau5.app.pro.
    #[cfg(not(windows))]
    fn product_id(app: &tauri::App) -> String {
        format!("{}.pro", app.config().identifier)
    }

    struct ProState {
        store: Store,
        /// Last known answer, for the synchronous check in start_job.
        unlocked: Arc<AtomicBool>,
    }

    pub fn setup(app: &tauri::App) {
        let unlocked = Arc::new(AtomicBool::new(false));
        let handle = app.handle().clone();
        let main_handle = app.handle().clone();
        let flag = unlocked.clone();

        #[cfg(windows)]
        let window = app
            .get_webview_window("main")
            .and_then(|w| w.hwnd().ok())
            .map_or(0, |hwnd| hwnd.0 as usize);
        #[cfg(not(windows))]
        let window = 0;

        let store = Store::new(Config {
            product_id: product_id(app),
            data_dir: app.path().app_data_dir().unwrap_or_default(),
            window,
            run_on_main: Arc::new(move |f| {
                let _ = main_handle.run_on_main_thread(f);
            }),
            on_change: Arc::new(move |now_unlocked| {
                flag.store(now_unlocked, Ordering::SeqCst);
                let status = ProStatus {
                    unlocked: now_unlocked,
                    store: true,
                    price: None,
                };
                let _ = handle.emit(PRO_EVENT, status);
            }),
        });
        app.manage(ProState { store, unlocked });
    }

    pub fn is_unlocked(app: &AppHandle) -> bool {
        app.state::<ProState>().unlocked.load(Ordering::SeqCst)
    }

    /// Runs a blocking store call off the async runtime's worker threads.
    async fn blocking<T: Send + 'static>(
        app: AppHandle,
        f: impl FnOnce(&ProState) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        tauri::async_runtime::spawn_blocking(move || f(&app.state::<ProState>()))
            .await
            .map_err(|e| e.to_string())?
    }

    fn current(state: &ProState) -> Result<ProStatus, String> {
        let status = state.store.status()?;
        state.unlocked.store(status.unlocked, Ordering::SeqCst);
        Ok(ProStatus {
            unlocked: status.unlocked,
            store: true,
            price: status.price,
        })
    }

    pub async fn status(app: AppHandle) -> Result<ProStatus, String> {
        blocking(app, current).await
    }

    pub async fn purchase(app: AppHandle) -> Result<PurchaseResult, String> {
        blocking(app, |state| {
            let outcome = match state.store.purchase()? {
                Purchase::Unlocked => PurchaseOutcome::Unlocked,
                Purchase::Cancelled => PurchaseOutcome::Cancelled,
                Purchase::Pending => PurchaseOutcome::Pending,
            };
            let status = match outcome {
                // Trust the purchase even if the license hasn't caught up yet.
                PurchaseOutcome::Unlocked => {
                    state.unlocked.store(true, Ordering::SeqCst);
                    ProStatus {
                        unlocked: true,
                        store: true,
                        price: None,
                    }
                }
                _ => current(state)?,
            };
            Ok(PurchaseResult { outcome, status })
        })
        .await
    }

    pub async fn restore(app: AppHandle) -> Result<ProStatus, String> {
        blocking(app, |state| {
            state.store.restore()?;
            current(state)
        })
        .await
    }
}

pub use imp::{is_unlocked, setup};

#[tauri::command]
pub async fn pro_status(app: AppHandle) -> Result<ProStatus, String> {
    imp::status(app).await
}

#[tauri::command]
pub async fn buy_pro(app: AppHandle) -> Result<PurchaseResult, String> {
    imp::purchase(app).await
}

#[tauri::command]
pub async fn restore_pro(app: AppHandle) -> Result<ProStatus, String> {
    imp::restore(app).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use automau5::KeyCombo;

    fn config(action: Action, interval_ms: u64, count: Option<u32>) -> JobConfig {
        JobConfig {
            action,
            interval_ms,
            count,
            keep_display_on: false,
            keys: Vec::new(),
            hold_ms: 100,
            jitter_pct: 0,
            move_range: automau5::MOVE_RANGE,
            pause_when_locked: false,
            min_battery_pct: None,
        }
    }

    #[test]
    fn free_tier() {
        assert_eq!(required_for(&config(Action::Move, 1000, Some(10))), None);
        assert_eq!(required_for(&config(Action::Type, 60_000, Some(1))), None);
        // Running until stopped is free, for every action.
        assert_eq!(required_for(&config(Action::Move, 1000, None)), None);
        assert_eq!(required_for(&config(Action::KeepAwake, 60_000, None)), None);
    }

    #[test]
    fn pro_features() {
        assert!(required_for(&config(Action::Click, 999, Some(10))).is_some());
        let locked = JobConfig { pause_when_locked: true, ..config(Action::KeepAwake, 60_000, None) };
        assert!(required_for(&locked).is_some());
        let battery = JobConfig { min_battery_pct: Some(20), ..config(Action::Move, 1000, Some(5)) };
        assert!(required_for(&battery).is_some());
        let keys = JobConfig {
            keys: vec!["space".parse::<KeyCombo>().unwrap()],
            ..config(Action::Type, 1000, Some(1))
        };
        assert!(required_for(&keys).is_some());
    }
}
