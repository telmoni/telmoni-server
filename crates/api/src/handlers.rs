//! Handlers and payload types grouped by OpenAPI resource.
//! `get_workspace` alone takes a workspace API key. Other protected routes
//! require a device-approved session.

pub(crate) mod api_keys;
pub(crate) mod sessions;
pub(crate) mod workspaces;
