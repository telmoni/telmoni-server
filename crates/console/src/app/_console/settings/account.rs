//! `/settings/account`: the name shown for the person, their email (the
//! provider's), and the workspace a sign-in opens in.

use serde::Deserialize;
use telmoni_types::WorkspaceId;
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
    components::{BUTTON, INPUT, SELECT, SETTING_FORM, name_maxlength, page_header, section_card},
    guard::{auth, form_error, page_error, require_me},
    links, load,
    notice::{flash, form_notice, typed},
};

#[page(with(Metadata::new().title("Account · Settings · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let auth = auth(cx);
    let workspaces = load::workspaces(cx).await?;
    let chosen = auth.home_workspace(me.id).await.map_err(page_error)?;
    let name = typed(cx, "name")
        .or(me.display_name.as_deref())
        .unwrap_or_default();
    let provider_name = me.name.as_deref();
    let name_help = match provider_name {
        Some(n) => format!("How you appear to others. Leave it blank to use your provider's: {n}."),
        None => "How you appear to others.".to_owned(),
    };
    Ok(view! {
        page_header(title: "Account")
        section_card(
            setting: true,
            title: "Name",
            description: name_help.as_str(),
            <form method="post" class=(SETTING_FORM)>
                <input type="hidden" name="intent" value="name">
                <input
                    type="text"
                    name="name"
                    value=(name)
                    maxlength=(name_maxlength())
                    autocomplete="name"
                    placeholder=(provider_name.unwrap_or("Your name"))
                    aria-label="Name"
                    class=(INPUT)
                >
                <button type="submit" class=(BUTTON)>"Save"</button>
            </form>
            form_notice()
        )
        section_card(
            setting: true,
            title: "Email",
            description: "From your identity provider; change it there, and it changes here at your next sign-in.",
            <p class="wrap-anywhere">(me.email.as_deref().unwrap_or("None given"))</p>
        )
        section_card(
            setting: true,
            title: "Home workspace",
            description: "Where signing in opens.",
            if workspaces.is_empty() {
                <p class="text-muted-foreground">
                    "You don't belong to a workspace yet."
                </p>
            } else {
                <form method="post" class=(SETTING_FORM)>
                    <input type="hidden" name="intent" value="home">
                    <select
                        name="workspace"
                        aria-label="Home workspace"
                        class=(class!(SELECT, "min-w-0 w-full"))
                    >
                        <option value="" selected=(chosen.is_none())>
                            "Your default workspace"
                        </option>
                        #[key(o.id.0.as_bytes())]
                        for o in workspaces.iter() {
                            <option
                                value=(o.id.to_string())
                                selected=(chosen == Some(o.id))
                            >
                                (&o.name)
                            </option>
                        }
                    </select>
                    <button type="submit" class=(BUTTON)>"Save"</button>
                </form>
            }
        )
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "lowercase")]
enum Change {
    Name { name: String },
    Home { workspace: String },
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    match change {
        Change::Name { name } => {
            auth(cx)
                .set_display_name(me.id, &name)
                .await
                .map_err(|e| form_error(cx, e, &[("name", &name)]))?;
        }
        Change::Home { workspace } => {
            // Empty: no choice. Anything else must be an id to be anyone's.
            let workspace = match workspace.as_str() {
                "" => None,
                given => Some(
                    given
                        .parse::<WorkspaceId>()
                        .map_err(|e| crate::guard::workspace_form_error(cx, e))?,
                ),
            };
            auth(cx)
                .set_home_workspace(me.id, workspace)
                .await
                .map_err(|e| crate::guard::workspace_form_error(cx, e))?;
        }
    }
    flash(cx, "Saved.");
    Ok(see_other(links::settings_account(cx)))
}
