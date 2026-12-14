use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::page,
    view::{View, class, view},
};

use crate::{
    components::{CARD, PaperPage, SPLASH_FRAME, paper_shell},
    guard::auth,
};

#[page(
    with(Metadata::new()
        .title("Plans · Telmoni")
        .description("Available plans and prices."))
)]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let service = auth(cx);
    let plans = service.public_plans();
    Ok(view! {
        paper_shell(
            page: PaperPage::Plans,
            <main
                class=(class!(
                    SPLASH_FRAME,
                    "flex flex-1 flex-col justify-center gap-6 py-12",
                ))
            >
                <h1 class="text-4xl font-medium tracking-tight">"Plans"</h1>
                if plans.is_empty() {
                    <p class="text-muted-foreground">
                        "This installation has no paid plans listed."
                    </p>
                } else {
                    <p class="text-muted-foreground">"Prices are per account."</p>
                    <dl class="plan-cards grid grid-cols-1 gap-page sm:grid-cols-3">
                        #[key(plan.key.as_str())]
                        for plan in &plans {
                            <div class=(class!(CARD, "flex flex-col gap-gutter px-gutter py-gutter"))>
                                <dt class="text-base font-medium">(&plan.name)</dt>
                                <dd class="text-sm tabular-nums">
                                    (&plan.price)
                                </dd>
                            </div>
                        }
                    </dl>
                    if let Some(note) = service.workspace_creation_note() {
                        <p class="max-w-prose text-sm text-muted-foreground">(note)</p>
                    }
                }
            </main>
        )
    })
}
