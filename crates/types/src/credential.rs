//! A workspace's API keys, as `/v1` and the console carry them.
use crate::CredentialId;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub id: CredentialId,
}

#[derive(Serialize)]
pub struct Issued {
    pub id: CredentialId,
    pub secret: String,
}

#[derive(Serialize)]
pub struct Page<T, K> {
    pub items: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<K>,
}
