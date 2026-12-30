//! The audit log's parts: the words for each action, its page, its table,
//! and its CSV export.

use telmoni_types::{
    AuditAction, WorkspaceId,
    dto::{AuditEvent, AuditLog},
};
use topcoat::{
    Result,
    context::Cx,
    router::{
        Body,
        error::forbidden,
        response::{IntoResponse, Response},
    },
    view::{View, class, component, view},
};

use crate::{
    components::{
        BUTTON, CARD, EMPTY, SECONDARY_BUTTON, TABLE_HEAD, TH, TIME_CELL, page_header, table_card,
        utc_time,
    },
    guard::{auth, page_error, require_me},
    links,
    pages::{SettingsLink, owner_link},
};

/// The most a page shows; the export has every line.
const PAGE_LIMIT: Option<i64> = Some(500);
/// The export: no limit.
const EVERY_LINE: Option<i64> = None;

/// What an action is called, in a few words.
#[must_use]
pub fn label(action: AuditAction) -> &'static str {
    match action {
        AuditAction::WorkspaceCreated => "Created the workspace",
        AuditAction::MemberCreated => "Created the owner membership",
        AuditAction::WorkspaceRenamed => "Renamed the workspace",
        AuditAction::MemberInvited => "Invited",
        AuditAction::MemberJoined => "Joined",
        AuditAction::MemberRoleChanged => "Changed the role of",
        AuditAction::MemberRemoved => "Removed",
        AuditAction::MemberLeft => "Left",
        AuditAction::MemberAccountDeleted => "Deleted their account",
        AuditAction::InviteRevoked => "Revoked an invitation",
        AuditAction::InviteDeclined => "Declined an invitation",
        AuditAction::CredentialIssued => "Issued a workspace API key",
        AuditAction::CredentialRevoked => "Revoked a workspace API key",
        AuditAction::McpGetWorkspace => "Read the workspace over MCP",
    }
}

/// The workspace's audit log page, with its export; or why the deployment
/// leaves it out, and for its owner the way to the deployment's page.
#[component]
pub async fn audit_page(cx: &Cx, workspace: WorkspaceId) -> Result<impl View> {
    let me = require_me(cx).await?;
    let (summary, log) = auth(cx)
        .audit_log(me.id, workspace, PAGE_LIMIT)
        .await
        .map_err(page_error)?;
    let export = links::audit_log_export(cx, workspace);
    Ok(view! {
        match log {
            AuditLog::Events(events) => {
                page_header(
                    title: "Audit log",
                    <a href=(export) download="" class=(SECONDARY_BUTTON)>
                        "Export CSV"
                    </a>
                )
                audit_table(events: events)
            }
            AuditLog::NotIncluded(why) => {
                page_header(title: "Audit log")
                not_included(why: why, link: owner_link(cx, &summary))
            }
        }
    })
}

/// Every line of the workspace's audit log, as a CSV download.
pub async fn export(cx: &Cx, workspace: WorkspaceId) -> Result<Csv> {
    let me = require_me(cx).await?;
    let (summary, log) = auth(cx)
        .audit_log(me.id, workspace, EVERY_LINE)
        .await
        .map_err(page_error)?;
    let events = log.events().ok_or_else(forbidden)?;
    Ok(Csv {
        filename: format!("{}-audit-log.csv", summary.id),
        events,
    })
}

/// The deployment does not include reading the log: why, and the way to its page.
#[component]
async fn not_included(cx: &Cx, why: String, link: Option<&SettingsLink>) -> Result<impl View> {
    Ok(view! {
        <div
            data-slot="not-included"
            class=(class!(
                CARD,
                "flex flex-col items-center gap-gutter px-gutter py-6 text-center text-sm",
            ))
        >
            <p class="text-muted-foreground">(why)</p>
            if let Some(link) = link {
                <a (links::nav(cx, (link.href)(cx))) class=(BUTTON)>
                    "Open "
                    (link.title)
                </a>
            }
        </div>
    })
}

/// The events, newest first.
#[component]
async fn audit_table(cx: &Cx, events: Vec<AuditEvent>) -> Result<impl View> {
    Ok(view! {
        if events.is_empty() {
            <p class=(class!(CARD, EMPTY))>"Nothing recorded yet."</p>
        } else {
            table_card(
                <thead class=(TABLE_HEAD)>
                    <tr class="border-b border-border">
                        <th class=(TH)>"When"</th>
                        <th class=(TH)>"Who"</th>
                        <th class=(TH)>"What"</th>
                    </tr>
                </thead>
                <tbody class="divide-y divide-border">
                    // No event has an id of its own: its place in the log.
                    #[key(index)]
                    for (index, e) in events.into_iter().enumerate() {
                        <tr data-action=(e.action.as_str())>
                            <td class=(TIME_CELL)>utc_time(at: &e.at)</td>
                            <td class="px-gutter py-2 font-medium">
                                <bdi>(&e.actor)</bdi>
                                if let Some(id) = e.actor_id {
                                    <div
                                        class="font-mono text-meta font-normal text-muted-foreground"
                                    >
                                        (id.to_string())
                                    </div>
                                }
                            </td>
                            <td class="px-gutter py-2">
                                (label(e.action))
                                if !e.detail.is_empty() {
                                    " "
                                    <bdi class="text-muted-foreground">(&e.detail)</bdi>
                                }
                            </td>
                        </tr>
                    }
                </tbody>
            )
        }
    })
}

/// The log as a CSV download.
pub struct Csv {
    filename: String,
    events: Vec<AuditEvent>,
}

/// A CSV field: quoted, quotes doubled; a leading `=`, `+`, `-` or `@` gets a
/// `'` so a spreadsheet does not run it as a formula.
fn field(value: &str) -> String {
    let safe = if value.starts_with(['=', '+', '-', '@']) {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    format!("\"{}\"", safe.replace('"', "\"\""))
}

impl IntoResponse for Csv {
    fn into_response(self, _cx: &Cx) -> Result<Response> {
        use std::fmt::Write;
        let mut body = String::from("at_utc,actor,actor_id,action,detail\n");
        for e in &self.events {
            let _ = writeln!(
                body,
                "{},{},{},{},{}",
                field(&e.at),
                field(&e.actor),
                field(&e.actor_id.map_or_default(|id| id.to_string())),
                field(e.action.as_str()),
                field(&e.detail),
            );
        }
        Ok(Response::builder()
            .header("Content-Type", "text/csv; charset=utf-8")
            .header(
                "Content-Disposition",
                format!("attachment; filename=\"{}\"", self.filename),
            )
            .body(Body::from(body))?)
    }
}

#[cfg(test)]
mod tests {
    use super::field;

    /// Quotes are doubled, and a formula's first character is defused.
    #[test]
    fn csv_fields_are_quoted_and_cannot_run_as_formulas() {
        assert_eq!(field("Ada \"the first\""), "\"Ada \"\"the first\"\"\"");
        assert_eq!(field("=HYPERLINK(1)"), "\"'=HYPERLINK(1)\"");
        assert_eq!(field("plain"), "\"plain\"");
    }
}
