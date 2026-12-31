//! The settings of the core together with the key of the provider. A key is no
//! setting: it lies in a file of its own, and only whether there is one is
//! told, never its value.

use cortex_core::Result;
use cortex_core::settings::SettingItem;
use cortex_core::store::Store;
use serde_json::Value;

use crate::keys::Keys;
use crate::leaves_this_computer;

pub const KEY_SETTING: &str = "model.key";
const ADDRESS: &str = "model.address";

pub fn list(store: &Store) -> Result<Vec<SettingItem>> {
    let mut items = store.list_settings()?;
    let Some(at) = items.iter().position(|i| i.key == ADDRESS) else {
        return Ok(items);
    };
    let address = items[at].value.as_str().unwrap_or_default().to_string();
    if !leaves_this_computer(&address).unwrap_or(false) {
        return Ok(items);
    }
    let has = Keys::in_folder(&store.paths().root).has(&address)?;
    let key = SettingItem {
        key: KEY_SETTING.into(),
        kind: "secret".into(),
        label: "Your key for this provider".into(),
        description: "Kept in a file that only you can read, sent to this provider and to nobody \
                      else, and never shown again."
            .into(),
        value: has.into(),
        default: false.into(),
        ..items[at].clone()
    };
    items.insert(at + 1, key);
    Ok(items)
}

fn change_key(store: &Store, key: &str) -> Result<()> {
    let items = store.list_settings()?;
    let address = items.iter().find(|i| i.key == ADDRESS);
    let address = address.and_then(|i| i.value.as_str()).unwrap_or_default();
    Keys::in_folder(&store.paths().root).change(address, key)
}

/// Saving a `model.` setting asks the model first, which can take long.
pub fn save(store: &Store, key: &str, value: &Value) -> Result<Vec<SettingItem>> {
    if key == KEY_SETTING {
        change_key(store, value.as_str().unwrap_or_default())?;
    } else {
        store.save_setting(key, value)?;
    }
    list(store)
}

pub fn reset(store: &Store, key: &str) -> Result<Vec<SettingItem>> {
    if key == KEY_SETTING {
        change_key(store, "")?;
    } else {
        store.reset_setting(key)?;
    }
    list(store)
}
