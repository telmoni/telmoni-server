//! The person's live CLI sign-ins, linked to their rows in Privacy.

use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, class, view},
};

use super::workspace;
use crate::{
    components::{
        CARD, EMPTY, Section, TABLE_HEAD, TH, TIME_CELL, machine_label, page_header, table_card,
        utc_time,
    },
    guard::{auth, page_error, require_me},
    links,
};

#[page(with(Section("Machines")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let machines = auth(cx)
        .machines(me.id, *workspace(cx)?)
        .await
        .map_err(page_error)?;
    Ok(view! {
        page_header(title: "Machines")
        if machines.is_empty() {
            <p class=(class!(CARD, EMPTY))>
                "No machines signed in. Run "
                <code>
                    "telmoni login --endpoint "
                    (links::home_absolute(cx))
                </code>
                " on a machine to register it."
            </p>
        } else {
            <p class="text-sm text-muted-foreground">
                "Only you can see your machines. Each CLI sign-in registers one machine across your workspaces. Sign out in Privacy to remove it."
            </p>
            table_card(
                <thead class=(TABLE_HEAD)>
                    <tr class="border-b border-border">
                        <th class=(TH)>"Machine"</th>
                        <th class=(TH)>"CLI sign-in"</th>
                        <th class=(TH)>"Last seen"</th>
                        <th class=(TH)><span class="sr-only">"Manage"</span></th>
                    </tr>
                </thead>
                <tbody class="divide-y divide-border">
                    #[key(s.machine.id.0.as_bytes())]
                    for s in &machines {
                        <tr>
                            <td class="px-gutter py-gutter">
                                machine_label(
                                    machine: &s.machine,
                                    user_agent: s.user_agent.as_deref()
                                )
                            </td>
                            <td class=(TIME_CELL)>
                                utc_time(at: &s.signed_in_at)
                                if let Some(place) = &s.location {
                                    <bdi class="block text-xs">(place)</bdi>
                                }
                            </td>
                            <td class=(TIME_CELL)>utc_time(at: &s.last_seen_at)</td>
                            <td class="px-gutter py-2 text-right">
                                <a
                                    href=(links::machine_session(cx, s.machine.id))
                                    class="whitespace-nowrap underline underline-offset-4"
                                >
                                    "View in Privacy"
                                </a>
                            </td>
                        </tr>
                    }
                </tbody>
            )
        }
    })
}
