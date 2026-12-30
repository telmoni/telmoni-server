use telmoni_types::{CredentialId, Error, credential::Credential};
use topcoat::{
    Result,
    context::Cx,
    router::{Body, path_param, response::Response},
};

use crate::{
    request::{auth, json_payload, page_after, workspace_session},
    response::json_result,
};

path_param!(key: CredentialId);

pub(crate) async fn list_api_keys(cx: &Cx) -> Result<Response> {
    let result = async {
        let (session, workspace) = workspace_session(cx).await?;
        auth(cx)
            .credentials(&session, workspace, page_after(cx)?)
            .await
    };
    json_result(cx, result.await)
}

pub(crate) async fn issue_api_key(cx: &Cx, body: Body) -> Result<Response> {
    let result = async {
        let (session, workspace) = workspace_session(cx).await?;
        auth(cx)
            .issue_credential(
                &session,
                workspace,
                json_payload::<Credential>(body).await?.id,
            )
            .await
    };
    json_result(cx, result.await)
}

pub(crate) async fn revoke_api_key(cx: &Cx) -> Result<Response> {
    let result = async {
        let (session, workspace) = workspace_session(cx).await?;
        auth(cx)
            .revoke_credential(
                &session,
                workspace,
                *key(cx).map_err(|_| Error::ResourceNotFound)?,
            )
            .await
    };
    json_result(cx, result.await)
}
