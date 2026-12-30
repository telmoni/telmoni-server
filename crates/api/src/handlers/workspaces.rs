use serde::{Deserialize, Serialize};
use telmoni_types::{Error, MembershipId, RequestId, WorkspaceId, dto};
use topcoat::{
    Result,
    context::Cx,
    router::{
        Body, StatusCode,
        response::{IntoResponse, Response},
    },
};

use crate::{
    request::{
        auth, json_payload, page_after, require_session, workspace_id, workspace_key,
        workspace_session,
    },
    response::{api_error, json_result, machine_headers, machine_json},
};

#[derive(Serialize)]
struct WorkspacePage<'a> {
    workspaces: Vec<WorkspaceSummary<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<MembershipId>,
}

/// A workspace the person belongs to.
#[derive(Serialize)]
struct WorkspaceSummary<'a> {
    id: WorkspaceId,
    name: &'a str,
    /// The workspace created with this account.
    default: bool,
}

impl<'a> From<&'a dto::WorkspaceSummary> for WorkspaceSummary<'a> {
    fn from(workspace: &'a dto::WorkspaceSummary) -> Self {
        Self {
            id: workspace.id,
            name: &workspace.name,
            default: workspace.is_own_default(),
        }
    }
}

pub(crate) async fn list_workspaces(cx: &Cx) -> Result<Response> {
    let session = match require_session(cx).await {
        Ok(session) => session,
        Err(error) => return api_error(cx, error),
    };
    let Ok(after) = page_after(cx) else {
        return api_error(
            cx,
            Error::Invalid("Use the membership cursor returned as next.".into()),
        );
    };
    let (found, next) = match auth(cx).workspace_page(&session, after).await {
        Ok(page) => page,
        Err(error) => return api_error(cx, error),
    };
    let workspaces = found.iter().map(Into::into).collect();
    machine_json(cx, StatusCode::OK, WorkspacePage { workspaces, next })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewWorkspace {
    /// The client's own: sent again, it founds nothing more.
    request: RequestId,
    name: String,
}

pub(crate) async fn create_workspace(cx: &Cx, body: Body) -> Result<Response> {
    let result = async {
        let session = require_session(cx).await?;
        let new: NewWorkspace = json_payload(body).await?;
        auth(cx)
            .create_workspace_once(&session, &new.name, new.request)
            .await
    };
    let result = result.await;
    json_result(
        cx,
        result
            .as_ref()
            .map(WorkspaceSummary::from)
            .map_err(Clone::clone),
    )
}

pub(crate) async fn delete_workspace(cx: &Cx) -> Result<Response> {
    let result = async {
        let (session, workspace) = workspace_session(cx).await?;
        auth(cx)
            .delete_workspace_from_device(&session, workspace)
            .await
    };
    if let Err(error) = result.await {
        return api_error(cx, error);
    }
    let mut response = StatusCode::NO_CONTENT.into_response(cx)?;
    machine_headers(&mut response);
    Ok(response)
}

/// The workspace a key opens.
#[derive(Serialize)]
struct KeyWorkspace {
    id: WorkspaceId,
    name: String,
}

pub(crate) async fn get_workspace(cx: &Cx) -> Result<Response> {
    let result = async {
        let found = auth(cx)
            .key_workspace(workspace_key(cx)?, workspace_id(cx).ok())
            .await?;
        Ok(KeyWorkspace {
            id: found.id,
            name: found.name,
        })
    };
    json_result(cx, result.await)
}
