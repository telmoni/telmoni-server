//! The person's signed-in devices, linked to their rows in Privacy.

use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, class, view},
};

use super::workspace;
use crate::{
    components::{
        CARD, EMPTY, Section, TABLE_HEAD, TH, TIME_CELL, device_label, page_header, table_card,
        utc_time,
    },
    guard::{auth, page_error, require_me},
    links,
};

#[page(with(Section("Devices")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let devices = auth(cx)
        .devices(me.id, *workspace(cx)?)
        .await
        .map_err(page_error)?;
    Ok(view! {
        page_header(
            title: "Devices",
            description: (!devices.is_empty()).then_some(
                "Only you can see your devices. Each sign-in from a device registers it once across your workspaces. Sign out in Privacy to remove it.",
            )
        )
        if devices.is_empty() {
            <p class=(class!(CARD, EMPTY))>
                "No devices signed in. Approve a code from a client that signs in at "
                <code>
                    (links::server_url(cx))
                    "v1/auth/device-codes"
                </code>
                "."
            </p>
        } else {
            table_card(
                access: true,
                <thead class=(TABLE_HEAD)>
                    <tr class="border-b border-border">
                        <th class=(TH)>"Device"</th>
                        <th class=(TH)>"Signed in"</th>
                        <th class=(TH)>"Last seen"</th>
                        <th class=(TH)><span class="sr-only">"Manage"</span></th>
                    </tr>
                </thead>
                <tbody class="divide-y divide-border">
                    #[key(s.device.id.0.as_bytes())]
                    for s in &devices {
                        <tr>
                            <td class="px-gutter py-gutter">
                                device_label(
                                    device: &s.device,
                                    user_agent: s.user_agent.as_deref()
                                )
                            </td>
                            <td class=(TIME_CELL)>
                                <span class="access-label" aria-hidden="true">
                                    "Signed in"
                                </span>
                                utc_time(at: &s.signed_in_at)
                                if let Some(place) = &s.location {
                                    <bdi class="block text-meta">(place)</bdi>
                                }
                            </td>
                            <td class=(TIME_CELL)>
                                <span class="access-label" aria-hidden="true">
                                    "Last seen"
                                </span>
                                utc_time(at: &s.last_seen_at)
                            </td>
                            <td class="px-gutter py-2 text-right">
                                <a
                                    href=(links::device_session(cx, s.device.id))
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
