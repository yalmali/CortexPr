//! The models of the server. The one for the chat answers; the one for search
//! compares texts by meaning and is the same that Cortex on this computer
//! uses. Each can run here or at a provider.
//!
//! A key goes in and never comes out: the page only learns that there is one.

use anyhow::Result;
use cortex_core::meaning::{ADDRESS_SETTING, NAME_SETTING};
use cortex_core::{CorePaths, CortexError, Store};
use cortex_link::ModelLink;
use cortex_link::keys::Keys;
use serde::Serialize;

use crate::chat::{Model, Purpose, memories, names_of};
use crate::store::ServerStore;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownModel {
    #[serde(flatten)]
    pub model: Model,
    /// What it is asked leaves this computer.
    pub far: bool,
    pub has_key: bool,
}

pub struct Models<'a> {
    pub store: &'a ServerStore,
    /// Cortex's own data; the keys lie there too, one file for all programs.
    pub memory: &'a CorePaths,
}

impl Models<'_> {
    fn keys(&self) -> Keys {
        Keys::in_folder(&self.memory.root)
    }

    fn shown(&self, model: Model) -> ShownModel {
        ShownModel {
            far: cortex_link::leaves_this_computer(&model.address).unwrap_or(false),
            has_key: self.keys().has(&model.address).unwrap_or(false),
            model,
        }
    }

    /// The one that was chosen for this; none if that of the chat does it.
    pub fn own(&self, purpose: Purpose) -> Result<Option<ShownModel>> {
        Ok(self.store.own_model(purpose)?.map(|m| self.shown(m)))
    }

    pub fn for_search(&self) -> cortex_core::Result<Option<ShownModel>> {
        let Some(store) = memories(self.memory)? else {
            return Ok(None);
        };
        let model = Model {
            address: store.setting_string(ADDRESS_SETTING),
            name: store.setting_string(NAME_SETTING),
        };
        Ok(store.has_text_model().then(|| self.shown(model)))
    }

    /// Models offered at this address, asked with the key if one is given.
    pub fn names(&self, address: &str, key: &str) -> cortex_core::Result<Vec<String>> {
        names_of(ModelLink::new(address, "")?.with_key(key)?)
    }

    /// Keep a key once it was accepted; an empty one is forgotten.
    pub fn change_key(&self, address: &str, key: &str) -> cortex_core::Result<()> {
        // Some providers show their list of models to everybody, so there only
        // a question tells whether the key is good.
        let mut models = Purpose::ALL
            .into_iter()
            .filter_map(|p| self.store.own_model(p).ok().flatten());
        if !key.is_empty()
            && let Some(model) = models.find(|m| cortex_link::same_place(&m.address, address))
        {
            let link = ModelLink::new(&model.address, &model.name)?.with_key(key)?;
            if link.is_far() {
                link.try_out()?;
            }
        }
        self.keys().change(address, key)
    }

    /// Let this model do that work, or with an empty address the one of the chat;
    /// for the chat itself that means none.
    pub fn use_for(
        &self,
        purpose: Purpose,
        address: &str,
        name: &str,
        key: &str,
    ) -> Result<Result<(), CortexError>> {
        if !address.is_empty()
            && !name.is_empty()
            && let Err(e) = self.try_and_keep(address, name, key)
        {
            return Ok(Err(e));
        }
        self.store.set_model_for(purpose, address, name)
    }

    fn try_and_keep(&self, address: &str, name: &str, key: &str) -> cortex_core::Result<()> {
        let link = ModelLink::new(address, name)?.with_key(key)?;
        // One on this computer may first have to be loaded from the disk.
        if link.is_far() {
            link.try_out()?;
        }
        if !key.is_empty() {
            self.keys().set(address, key)?;
        }
        Ok(())
    }

    /// Let this model compare texts, or none with an empty address. It has to
    /// show that it tells related texts from others.
    pub fn use_for_search(&self, address: &str, name: &str, key: &str) -> cortex_core::Result<()> {
        if address.is_empty() {
            return match memories(self.memory)? {
                Some(store) => store.disconnect_text_model(),
                None => Ok(()),
            };
        }
        if !key.is_empty() {
            self.keys().change(address, key)?;
        }
        Store::open(self.memory)?.connect_text_model(address, name)?;
        Ok(())
    }
}
