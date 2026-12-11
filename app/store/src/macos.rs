//! Mac App Store non-consumable through StoreKit 1.
//!
//! StoreKit 1 is deprecated in favor of StoreKit 2, which is Swift-only.
//! It still works and passes App Review; moving to StoreKit 2 would need a
//! Swift bridge built on macOS.
//!
//! StoreKit calls the transaction observer on the main thread, but product
//! request callbacks can arrive on any thread, so all shared state lives
//! behind mutexes in one process-wide `Shared`.
#![allow(deprecated)]

use crate::{Config, OnChange, Purchase, RunOnMain, Status};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AnyThread};
use objc2_foundation::{
    NSArray, NSError, NSNumberFormatter, NSNumberFormatterStyle, NSObject, NSObjectProtocol, NSSet, NSString,
};
use objc2_store_kit::{
    SKErrorCode, SKErrorDomain, SKPayment, SKPaymentQueue, SKPaymentTransaction, SKPaymentTransactionObserver,
    SKPaymentTransactionState, SKProduct, SKProductsRequest, SKProductsRequestDelegate, SKProductsResponse, SKRequest,
    SKRequestDelegate,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// How long to wait for the App Store to load the product.
const PRODUCT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long to wait for a purchase or restore. Long, because the user may be
/// signing in or reading the sheet.
const PURCHASE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// An Objective-C object handed between threads. Only used for objects that
/// are immutable after creation (`SKProduct`) or only messaged in thread-safe
/// ways (keeping the observer and request alive).
struct Shareable<T>(T);
unsafe impl<T> Send for Shareable<T> {}

struct Shared {
    product_id: String,
    file: PathBuf,
    unlocked: AtomicBool,
    on_change: OnChange,
    product: Mutex<Option<Shareable<Retained<SKProduct>>>>,
    /// Kept alive until it answers; StoreKit doesn't retain it.
    request: Mutex<Option<Shareable<Retained<SKProductsRequest>>>>,
    /// Kept alive for the app's lifetime.
    observer: Mutex<Option<Shareable<Retained<Observer>>>>,
    product_waiters: Mutex<Vec<SyncSender<Result<(), String>>>>,
    purchase_waiter: Mutex<Option<SyncSender<Result<Purchase, String>>>>,
    restore_waiter: Mutex<Option<SyncSender<Result<bool, String>>>>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn shared() -> &'static Arc<Shared> {
    SHARED.get().expect("store not initialized")
}

impl Shared {
    fn set_unlocked(&self, unlocked: bool) {
        let result = if unlocked {
            std::fs::create_dir_all(self.file.parent().unwrap_or(&self.file))
                .and_then(|_| std::fs::write(&self.file, &self.product_id))
        } else {
            std::fs::remove_file(&self.file).or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            })
        };
        if let Err(e) = result {
            eprintln!("automau5-store: couldn't save the unlock state: {e}");
        }
        if self.unlocked.swap(unlocked, Ordering::SeqCst) != unlocked {
            (self.on_change)(unlocked);
        }
    }

    fn finish_products(&self, result: Result<(), String>) {
        self.request.lock().unwrap().take();
        for waiter in self.product_waiters.lock().unwrap().drain(..) {
            let _ = waiter.send(result.clone());
        }
    }

    fn finish_purchase(&self, result: Result<Purchase, String>) {
        if let Some(waiter) = self.purchase_waiter.lock().unwrap().take() {
            let _ = waiter.send(result);
        }
    }

    fn finish_restore(&self, result: Result<bool, String>) {
        if let Some(waiter) = self.restore_waiter.lock().unwrap().take() {
            let _ = waiter.send(result);
        }
    }
}

fn is_cancel(error: &NSError) -> bool {
    error.code() == SKErrorCode::PaymentCancelled.0 && &*error.domain() == unsafe { SKErrorDomain }
}

fn describe(error: &NSError) -> String {
    format!("App Store: {}", error.localizedDescription())
}

fn format_price(product: &SKProduct) -> Option<String> {
    unsafe {
        let formatter = NSNumberFormatter::new();
        formatter.setNumberStyle(NSNumberFormatterStyle::CurrencyStyle);
        formatter.setLocale(Some(&product.priceLocale()));
        formatter.stringFromNumber(&product.price()).map(|s| s.to_string())
    }
}

fn handle_transactions(queue: &SKPaymentQueue, transactions: &NSArray<SKPaymentTransaction>) {
    let shared = shared();
    for transaction in transactions.iter() {
        let state = unsafe { transaction.transactionState() };
        let ours = unsafe { transaction.payment().productIdentifier() }.to_string() == shared.product_id;
        match state {
            SKPaymentTransactionState::Purchased | SKPaymentTransactionState::Restored => {
                if ours {
                    shared.set_unlocked(true);
                    if state == SKPaymentTransactionState::Purchased {
                        shared.finish_purchase(Ok(Purchase::Unlocked));
                    }
                }
                unsafe { queue.finishTransaction(&transaction) };
            }
            SKPaymentTransactionState::Failed => {
                if ours {
                    let error = unsafe { transaction.error() };
                    shared.finish_purchase(match error {
                        Some(e) if is_cancel(&e) => Ok(Purchase::Cancelled),
                        Some(e) => Err(describe(&e)),
                        None => Err("App Store: the purchase failed".into()),
                    });
                }
                unsafe { queue.finishTransaction(&transaction) };
            }
            SKPaymentTransactionState::Deferred if ours => shared.finish_purchase(Ok(Purchase::Pending)),
            _ => {} // Purchasing, or deferred for another product: wait for the next update.
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "Automau5StoreObserver"]
    struct Observer;

    unsafe impl NSObjectProtocol for Observer {}

    unsafe impl SKPaymentTransactionObserver for Observer {
        #[unsafe(method(paymentQueue:updatedTransactions:))]
        fn updated_transactions(&self, queue: &SKPaymentQueue, transactions: &NSArray<SKPaymentTransaction>) {
            handle_transactions(queue, transactions);
        }

        #[unsafe(method(paymentQueueRestoreCompletedTransactionsFinished:))]
        fn restore_finished(&self, _queue: &SKPaymentQueue) {
            let shared = shared();
            shared.finish_restore(Ok(shared.unlocked.load(Ordering::SeqCst)));
        }

        #[unsafe(method(paymentQueue:restoreCompletedTransactionsFailedWithError:))]
        fn restore_failed(&self, _queue: &SKPaymentQueue, error: &NSError) {
            let shared = shared();
            shared.finish_restore(if is_cancel(error) {
                Ok(shared.unlocked.load(Ordering::SeqCst))
            } else {
                Err(describe(error))
            });
        }

        #[unsafe(method(paymentQueue:didRevokeEntitlementsForProductIdentifiers:))]
        fn revoked(&self, _queue: &SKPaymentQueue, product_identifiers: &NSArray<NSString>) {
            let shared = shared();
            if product_identifiers.iter().any(|id| id.to_string() == shared.product_id) {
                shared.set_unlocked(false);
            }
        }
    }

    unsafe impl SKRequestDelegate for Observer {
        #[unsafe(method(request:didFailWithError:))]
        fn request_failed(&self, _request: &SKRequest, error: &NSError) {
            shared().finish_products(Err(describe(error)));
        }
    }

    unsafe impl SKProductsRequestDelegate for Observer {
        #[unsafe(method(productsRequest:didReceiveResponse:))]
        fn received_products(&self, _request: &SKProductsRequest, response: &SKProductsResponse) {
            let shared = shared();
            let product = unsafe { response.products() }
                .iter()
                .find(|p| unsafe { p.productIdentifier() }.to_string() == shared.product_id);
            match product {
                Some(product) => {
                    *shared.product.lock().unwrap() = Some(Shareable(product));
                    shared.finish_products(Ok(()));
                }
                None => shared.finish_products(Err(format!(
                    "App Store: product \"{}\" not found. Pro isn't available right now.",
                    shared.product_id
                ))),
            }
        }
    }
);

impl Observer {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

pub struct Store {
    shared: Arc<Shared>,
    run_on_main: RunOnMain,
}

impl Store {
    pub fn new(config: Config) -> Store {
        let file = config.data_dir.join("pro-unlocked");
        let unlocked = std::fs::read_to_string(&file).is_ok_and(|id| id == config.product_id);
        let state = SHARED
            .get_or_init(|| {
                Arc::new(Shared {
                    product_id: config.product_id,
                    file,
                    unlocked: AtomicBool::new(unlocked),
                    on_change: config.on_change,
                    product: Mutex::new(None),
                    request: Mutex::new(None),
                    observer: Mutex::new(None),
                    product_waiters: Mutex::new(Vec::new()),
                    purchase_waiter: Mutex::new(None),
                    restore_waiter: Mutex::new(None),
                })
            })
            .clone();

        // Register the observer on the main thread, so StoreKit reports there.
        (config.run_on_main)(Box::new(|| {
            let shared = shared();
            let mut slot = shared.observer.lock().unwrap();
            if slot.is_none() {
                let observer = Observer::new();
                unsafe { SKPaymentQueue::defaultQueue().addTransactionObserver(ProtocolObject::from_ref(&*observer)) };
                *slot = Some(Shareable(observer));
            }
        }));

        Store {
            shared: state,
            run_on_main: config.run_on_main,
        }
    }

    /// Loads the product from the App Store if it isn't loaded yet.
    fn load_product(&self) -> Result<Retained<SKProduct>, String> {
        if let Some(product) = self.shared.product.lock().unwrap().as_ref() {
            return Ok(product.0.clone());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared.product_waiters.lock().unwrap().push(tx);
        (self.run_on_main)(Box::new(|| {
            let shared = shared();
            let request = {
                let mut request_slot = shared.request.lock().unwrap();
                if request_slot.is_some() {
                    return; // Already loading; its answer reaches every waiter.
                }
                let observer = shared.observer.lock().unwrap();
                let Some(observer) = observer.as_ref() else {
                    drop(request_slot);
                    shared.finish_products(Err("App Store: not ready yet".into()));
                    return;
                };
                let ids = NSSet::from_retained_slice(&[NSString::from_str(&shared.product_id)]);
                let request =
                    unsafe { SKProductsRequest::initWithProductIdentifiers(SKProductsRequest::alloc(), &ids) };
                unsafe { request.setDelegate(Some(ProtocolObject::from_ref(&*observer.0))) };
                *request_slot = Some(Shareable(request.clone()));
                request
            };
            // Started with no locks held, in case it answers right away.
            unsafe { request.start() };
        }));
        rx.recv_timeout(PRODUCT_TIMEOUT)
            .map_err(|_| "App Store: timed out loading the product".to_string())??;
        let product = self.shared.product.lock().unwrap();
        product
            .as_ref()
            .map(|p| p.0.clone())
            .ok_or_else(|| "App Store: the product didn't load".into())
    }

    pub fn status(&self) -> Result<Status, String> {
        if self.shared.unlocked.load(Ordering::SeqCst) {
            return Ok(Status {
                unlocked: true,
                price: None,
            });
        }
        let product = self.load_product()?;
        Ok(Status {
            unlocked: self.shared.unlocked.load(Ordering::SeqCst),
            price: format_price(&product),
        })
    }

    pub fn purchase(&self) -> Result<Purchase, String> {
        if self.shared.unlocked.load(Ordering::SeqCst) {
            return Ok(Purchase::Unlocked);
        }
        if !unsafe { SKPaymentQueue::canMakePayments() } {
            return Err("Purchases are turned off on this Mac (Screen Time → Content & Privacy).".into());
        }
        let product = Shareable(self.load_product()?);
        let (tx, rx) = mpsc::sync_channel(1);
        if self.shared.purchase_waiter.lock().unwrap().replace(tx).is_some() {
            return Err("A purchase is already in progress".into());
        }
        (self.run_on_main)(Box::new(move || {
            let product = product;
            unsafe { SKPaymentQueue::defaultQueue().addPayment(&SKPayment::paymentWithProduct(&product.0)) };
        }));
        let result = rx.recv_timeout(PURCHASE_TIMEOUT);
        self.shared.purchase_waiter.lock().unwrap().take();
        result.map_err(|_| "App Store: the purchase timed out".to_string())?
    }

    pub fn restore(&self) -> Result<bool, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        if self.shared.restore_waiter.lock().unwrap().replace(tx).is_some() {
            return Err("A restore is already in progress".into());
        }
        (self.run_on_main)(Box::new(|| unsafe {
            SKPaymentQueue::defaultQueue().restoreCompletedTransactions();
        }));
        let result = rx.recv_timeout(PURCHASE_TIMEOUT);
        self.shared.restore_waiter.lock().unwrap().take();
        result.map_err(|_| "App Store: the restore timed out".to_string())?
    }
}
