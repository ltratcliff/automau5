//! Microsoft Store add-on through Windows.Services.Store. Only works in the
//! Store-installed MSIX package: an unpackaged exe has no Store identity.

use crate::{Config, Purchase, RunOnMain, Status};
use std::sync::mpsc;
use windows::core::{Interface, HSTRING};
use windows::Services::Store::{StoreContext, StoreProduct, StorePurchaseStatus};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::IInitializeWithWindow;
use windows_collections::IIterable;

pub struct Store {
    token: HSTRING,
    window: usize,
    run_on_main: RunOnMain,
}

/// A desktop app's StoreContext has no window of its own, so dialogs need
/// one: without it, RequestPurchaseAsync fails.
fn context(window: usize) -> windows::core::Result<StoreContext> {
    let context = StoreContext::GetDefault()?;
    if window != 0 {
        unsafe {
            context
                .cast::<IInitializeWithWindow>()?
                .Initialize(HWND(window as *mut _))?
        };
    }
    Ok(context)
}

fn message(e: windows::core::Error) -> String {
    format!("Microsoft Store: {}", e.message())
}

impl Store {
    pub fn new(config: Config) -> Store {
        Store {
            token: HSTRING::from(config.product_id),
            window: config.window,
            run_on_main: config.run_on_main,
        }
    }

    fn owned(&self, context: &StoreContext) -> windows::core::Result<bool> {
        let license = context.GetAppLicenseAsync()?.join()?;
        for pair in license.AddOnLicenses()? {
            let license = pair.Value()?;
            if license.InAppOfferToken()? == self.token && license.IsActive()? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn product(&self, context: &StoreContext) -> windows::core::Result<Option<StoreProduct>> {
        let kinds = IIterable::<HSTRING>::from(vec![HSTRING::from("Durable")]);
        let result = context.GetAssociatedStoreProductsAsync(&kinds)?.join()?;
        result.ExtendedError()?.ok()?;
        for pair in result.Products()? {
            let product = pair.Value()?;
            if product.InAppOfferToken()? == self.token {
                return Ok(Some(product));
            }
        }
        Ok(None)
    }

    pub fn status(&self) -> Result<Status, String> {
        let context = context(0).map_err(message)?;
        if self.owned(&context).map_err(message)? {
            return Ok(Status {
                unlocked: true,
                price: None,
            });
        }
        // The license can lag right after a purchase; the product listing doesn't.
        let product = self.product(&context).map_err(message)?;
        let unlocked = match &product {
            Some(p) => p.IsInUserCollection().map_err(message)?,
            None => false,
        };
        let price = match (&product, unlocked) {
            (Some(p), false) => p.Price().and_then(|p| p.FormattedPrice()).ok().map(|s| s.to_string()),
            _ => None,
        };
        Ok(Status { unlocked, price })
    }

    pub fn purchase(&self) -> Result<Purchase, String> {
        let context = context(0).map_err(message)?;
        let product = self
            .product(&context)
            .map_err(message)?
            .ok_or("Pro isn't available in the Microsoft Store right now. Try again later.")?;
        if product.IsInUserCollection().map_err(message)? {
            return Ok(Purchase::Unlocked);
        }
        let store_id = product.StoreId().map_err(message)?;

        // Start the purchase on the UI thread, which owns the dialog's parent
        // window, then wait for it here so the UI stays responsive.
        let (tx, rx) = mpsc::sync_channel(1);
        let window = self.window;
        (self.run_on_main)(Box::new(move || {
            let _ = tx.send(start_purchase(window, &store_id));
        }));
        let operation = rx
            .recv()
            .map_err(|_| "The app closed before the purchase started".to_string())?
            .map_err(message)?;
        let result = operation.join().map_err(message)?;

        match result.Status().map_err(message)? {
            StorePurchaseStatus::Succeeded | StorePurchaseStatus::AlreadyPurchased => Ok(Purchase::Unlocked),
            StorePurchaseStatus::NotPurchased => Ok(Purchase::Cancelled),
            StorePurchaseStatus::NetworkError => {
                Err("Couldn't reach the Microsoft Store. Check your connection and try again.".into())
            }
            status => {
                let code = result.ExtendedError().map(|e| e.0).unwrap_or_default();
                Err(format!(
                    "The Microsoft Store couldn't complete the purchase (status {}, 0x{code:08X}).",
                    status.0
                ))
            }
        }
    }

    /// Windows syncs Store licenses itself, so restoring is just a fresh check.
    pub fn restore(&self) -> Result<bool, String> {
        self.status().map(|s| s.unlocked)
    }
}

fn start_purchase(
    window: usize,
    store_id: &HSTRING,
) -> windows::core::Result<windows_future::IAsyncOperation<windows::Services::Store::StorePurchaseResult>> {
    context(window)?.RequestPurchaseAsync(store_id)
}
