//! Public `/v1` routes. Each entry names a module in `handlers/` and its function.
use topcoat::{
    Result,
    context::Cx,
    router::{Body, response::Response, route},
};

use crate::handlers;

// Keep Topcoat's route discovery and pass a body only to handlers that read one.
macro_rules! routes {
    ($($method:ident $path:literal => $resource:ident::$handler:ident $(($body:ident))?;)*) => {
        $(
            #[route($method $path)]
            async fn $handler(cx: &Cx $(, $body: Body)?) -> Result<Response> {
                handlers::$resource::$handler(cx $(, $body)?).await
            }
        )*
    };
}

routes! {
    // Sign-in and sessions
    POST   "/v1/auth/browser-sign-ins" => sessions::start_browser_sign_in(body);
    POST   "/v1/auth/device-codes" => sessions::start_device_sign_in;
    POST   "/v1/auth/token" => sessions::exchange_token(body);
    GET    "/v1/auth/session" => sessions::get_session;
    DELETE "/v1/auth/session" => sessions::end_session;

    // Workspaces
    GET    "/v1/workspaces" => workspaces::list_workspaces;
    POST   "/v1/workspaces" => workspaces::create_workspace(body);
    GET    "/v1/workspaces/{workspace}" => workspaces::get_workspace;
    DELETE "/v1/workspaces/{workspace}" => workspaces::delete_workspace;

    // Workspace API keys
    GET    "/v1/workspaces/{workspace}/api-keys" => api_keys::list_api_keys;
    POST   "/v1/workspaces/{workspace}/api-keys" => api_keys::issue_api_key(body);
    DELETE "/v1/workspaces/{workspace}/api-keys/{key}" => api_keys::revoke_api_key;
}
