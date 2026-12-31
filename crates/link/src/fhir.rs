//! Reading from an address that speaks FHIR, with a token that goes only
//! there.

use cortex_core::{CortexError, Result};
use serde_json::Value;

use crate::fetch::{Asked, clean, get_once, is_local};
use crate::keys::Keys;

fn name(source: i64) -> String {
    format!("health:{source}")
}

pub fn keep_token(keys: &Keys, source: i64, token: &str) -> Result<()> {
    if token.len() > 16_384 || !token.bytes().all(|b| (b'!'..=b'~').contains(&b)) {
        return Err(CortexError::invalid("this does not look like a token"));
    }
    keys.keep(&name(source), token)
}

pub fn forget_token(keys: &Keys, source: i64) -> Result<()> {
    keys.forget(&name(source)).map(|_| ())
}

/// One page. `base` is what the owner connected: a next page that lies
/// elsewhere is not asked, because it would get the token. The inner error is
/// the status of an address that does not have or show this.
pub fn get(
    keys: &Keys,
    source: i64,
    base: &str,
    page: &str,
) -> Result<std::result::Result<Value, u16>> {
    let (base, page) = (clean(base)?, clean(page)?);
    if base.origin() != page.origin() {
        return Err(CortexError::security(
            "the next page lies at another address",
        ));
    }
    let local = is_local(&base);
    if page.scheme() != "https" && !local {
        return Err(CortexError::security(
            "health data only comes over https://",
        ));
    }
    let token = keys.get(&name(source))?;
    let line = token.map(|t| format!("Bearer {t}")).unwrap_or_default();
    let asked = Asked {
        agent: "Mozilla/5.0 (compatible; Cortex)",
        accept: "application/fhir+json, application/json",
        lines: &[("Authorization", &line)],
    };
    let (status, body) = get_once(&page, local, &asked)?;
    match status {
        200 => serde_json::from_slice(&body).map(Ok).map_err(|_| {
            CortexError::Unavailable("the address does not answer with FHIR in JSON".into())
        }),
        401 => Err(CortexError::Unavailable("health_token".into())),
        400..=499 => Ok(Err(status)),
        status => Err(CortexError::Unavailable(format!(
            "the address answered {status}"
        ))),
    }
}
