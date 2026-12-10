//! `/settings/billing`: the account's plan, the others it can move to, and
//! the way to its cards and invoices. Only when this build takes payments.

use serde::Deserialize;
use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        content::Form,
        error::{SeeOther, see_other},
        page, route,
    },
    view::{View, class, view},
};

use crate::{
    components::{BADGE, BUTTON, CARD, SECONDARY_BUTTON, page_header},
    guard::{auth, form_error, page_error, require_me},
    links,
    notice::form_notice,
};

#[page(with(Metadata::new().title("Billing · Settings · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let status = auth(cx).billing_status(me.id).await.map_err(page_error)?;
    Ok(view! {
        page_header(
            title: "Billing",
            if status.manageable {
                <form method="post">
                    <input type="hidden" name="intent" value="manage">
                    <button type="submit" class=(SECONDARY_BUTTON)>
                        "Manage billing"
                    </button>
                </form>
            }
        )
        if let Some(note) = &status.note {
            <p class="text-sm text-muted-foreground">(note)</p>
        }
        form_notice()
        <ul class="grid grid-cols-1 gap-page sm:grid-cols-3">
            #[key(plan.key.as_str())]
            for plan in &status.plans {
                // The plan's key, and whether it is the current one, for the
                // browser suite: names and prices are each deployment's.
                <li
                    data-plan=(&plan.key)
                    data-current=(plan.current)
                    class=(class!(CARD, "flex flex-col gap-gutter px-gutter py-gutter"))
                >
                    <div class="flex items-center justify-between gap-gutter">
                        <h2 class="text-base font-medium">(&plan.name)</h2>
                        if plan.current {
                            <span class=(BADGE)>"Current"</span>
                        }
                    </div>
                    <p class="text-sm tabular-nums">(&plan.price)</p>
                    if !plan.current {
                        <form method="post" class="mt-auto">
                            <input type="hidden" name="intent" value="change">
                            <input type="hidden" name="plan" value=(&plan.key)>
                            <button type="submit" class=(class!(BUTTON, "w-full"))>
                                "Move to "
                                (&plan.name)
                            </button>
                        </form>
                    }
                </li>
            }
        </ul>
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "lowercase")]
enum Ask {
    Change { plan: String },
    Manage,
}

/// Off to whoever takes the payments, coming back here.
#[route(POST)]
async fn ask(cx: &Cx, Form(ask): Form<Ask>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let back = links::absolute(cx, &links::billing(cx));
    let to = match ask {
        Ask::Change { plan } => auth(cx).change_plan(me, &plan, &back).await,
        Ask::Manage => auth(cx).manage_billing(me.id, &back).await,
    }
    .map_err(|e| form_error(cx, e, &[]))?;
    Ok(see_other(to))
}
