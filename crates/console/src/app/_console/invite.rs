//! `/invite/{token}`.

pub mod token;

use topcoat::router::{LayerFn, Path, request};

/// The URL holds a bearer token even on a trailing-slash redirect or a method error.
pub fn privacy() -> LayerFn {
    LayerFn::new(None::<&Path>, |cx, body, next| {
        let folder = crate::links::invite_folder(cx);
        if request::original_uri(cx).path().starts_with(&folder) {
            crate::guard::unframed(cx);
            crate::guard::private_headers(cx);
        }
        next.run(cx, body)
    })
}
