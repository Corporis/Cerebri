//! API keys live in the Keychain and nowhere else.

use crate::Provider;

#[cfg(target_os = "macos")]
const SERVICE: &str = "dev.corporis.cerebri";

#[cfg(target_os = "macos")]
pub fn save(provider: Provider, key: &str) -> Result<(), String> {
    security_framework::passwords::set_generic_password(SERVICE, provider.id(), key.as_bytes())
        .map_err(|e| format!("The Keychain did not take the key: {e}"))
}

#[cfg(target_os = "macos")]
pub fn read(provider: Provider) -> Option<String> {
    let bytes = security_framework::passwords::get_generic_password(SERVICE, provider.id()).ok()?;
    String::from_utf8(bytes).ok()
}

/// Looks for the entry without reading it, so the Keychain does not ask.
#[cfg(target_os = "macos")]
pub fn exists(provider: Provider) -> bool {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    ItemSearchOptions::new()
        .class(ItemClass::generic_password())
        .service(SERVICE)
        .account(provider.id())
        .load_attributes(true)
        .search()
        .is_ok_and(|found| !found.is_empty())
}

#[cfg(target_os = "macos")]
pub fn delete(provider: Provider) {
    security_framework::passwords::delete_generic_password(SERVICE, provider.id()).ok();
}

// Phase G brings the stores of other systems.
#[cfg(not(target_os = "macos"))]
pub fn save(_: Provider, _: &str) -> Result<(), String> {
    Err("API keys can only be stored on a Mac for now.".into())
}
#[cfg(not(target_os = "macos"))]
pub fn read(_: Provider) -> Option<String> {
    None
}
#[cfg(not(target_os = "macos"))]
pub fn exists(_: Provider) -> bool {
    false
}
#[cfg(not(target_os = "macos"))]
pub fn delete(_: Provider) {}
