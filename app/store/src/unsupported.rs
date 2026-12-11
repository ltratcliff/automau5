use crate::{Config, Purchase, Status};

const UNAVAILABLE: &str = "In-app purchases are only available in the Microsoft Store and Mac App Store versions";

pub struct Store;

impl Store {
    pub fn new(_config: Config) -> Store {
        Store
    }

    pub fn status(&self) -> Result<Status, String> {
        Err(UNAVAILABLE.into())
    }

    pub fn purchase(&self) -> Result<Purchase, String> {
        Err(UNAVAILABLE.into())
    }

    pub fn restore(&self) -> Result<bool, String> {
        Err(UNAVAILABLE.into())
    }
}
