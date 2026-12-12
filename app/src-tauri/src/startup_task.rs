//! Launch at login for the packaged (MSIX, Microsoft Store) Windows build.
//!
//! Windows ignores a packaged app's registry Run key, so the package manifest
//! declares a `StartupTask` instead, and the app turns it on and off.
//! Unpackaged builds have no package identity and keep using the Run key.

/// Must match the TaskId in app/msix/Package.appxmanifest.
#[cfg(any(windows, test))]
const TASK_ID: &str = "Automau5Startup";

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::TASK_ID;
    use windows::core::{Result, HSTRING};
    use windows::ApplicationModel::Activation::ActivationKind;
    use windows::ApplicationModel::{AppInstance, Package, StartupTask, StartupTaskState};

    /// Whether the app is running from an installed MSIX package.
    pub fn is_packaged() -> bool {
        Package::Current().is_ok()
    }

    /// Runs `f` on a thread of its own and waits for it. These calls block on
    /// WinRT operations, which mustn't happen on the UI thread's COM apartment.
    fn off_ui_thread<T: Send + 'static>(
        f: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> std::result::Result<T, String> {
        std::thread::spawn(f)
            .join()
            .map_err(|_| "the startup task check failed".to_string())?
            .map_err(|e| e.message())
    }

    fn task() -> Result<StartupTask> {
        StartupTask::GetAsync(&HSTRING::from(TASK_ID))?.join()
    }

    fn is_on(state: StartupTaskState) -> bool {
        matches!(state, StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy)
    }

    pub fn is_enabled() -> std::result::Result<bool, String> {
        off_ui_thread(|| Ok(is_on(task()?.State()?)))
    }

    /// Once someone turns the app off in Windows' own startup settings, only
    /// they can turn it back on, so this opens that page for them.
    pub fn set_enabled(enable: bool) -> std::result::Result<(), String> {
        let state = off_ui_thread(move || {
            let task = task()?;
            if enable {
                task.RequestEnableAsync()?.join()
            } else {
                task.Disable()?;
                task.State()
            }
        })?;
        if !enable || is_on(state) {
            return Ok(());
        }
        if state == StartupTaskState::DisabledByUser {
            let _ = std::process::Command::new("explorer.exe").arg("ms-settings:startupapps").spawn();
            return Err("turned off in Windows Settings > Apps > Startup".into());
        }
        Err("Windows didn't allow it".into())
    }

    /// Whether Windows started the app through the startup task, which can't
    /// pass arguments.
    pub fn launched_by_task() -> bool {
        is_packaged()
            && AppInstance::GetActivatedEventArgs()
                .and_then(|args| args.Kind())
                .is_ok_and(|kind| kind == ActivationKind::StartupTask)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn manifest_declares_the_task() {
        let manifest = include_str!("../../msix/Package.appxmanifest");
        assert!(manifest.contains(&format!("TaskId=\"{}\"", super::TASK_ID)));
    }
}
