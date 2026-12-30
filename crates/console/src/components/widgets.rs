//! What pages build with: cards, headers, confirmations, copy buttons,
//! searches and times.

use std::borrow::Cow;

use telmoni_types::{RequestId, Role, dto::Device};
use topcoat::{
    Result,
    context::Cx,
    icon::{IconData, icon},
    view::{Attributes, Child, View, attributes, class, component, element_id, view},
};

use super::{
    classes::{
        BADGE, BUTTON, CARD, DANGER, ICON_BUTTON, INPUT, QUIET, SECONDARY_BUTTON, SETTING_FORM,
    },
    icons::COPY,
    menu::MENU_BOX,
    text::{cli_name, name_maxlength},
};
use crate::{
    links::{self},
    notice::{Notice, field_notice, form_notice, notice, typed},
};

/// How many rows a page's list shows before its search finds the rest.
pub const LIST_SHOWN: i64 = 100;

/// A button that asks first: it opens a small popover saying what will
/// happen, whose own button submits `child` (the form's hidden fields) to
/// `action` (this page by default). It is the word `label`, or `glyph` named
/// by it; `form` reaches the form, for a script of its own. Works without
/// JavaScript (the popover is HTML's).
#[component]
pub async fn confirm(
    cx: &Cx,
    label: &'static str,
    #[into] question: Cow<'static, str>,
    #[default] danger: bool,
    #[default] action: Option<String>,
    #[default] glyph: Option<IconData>,
    #[default] mut form: Attributes,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    // The button and its popover share an id of this confirmation's own.
    let id = element_id(cx);
    Ok(view! {
        if let Some(glyph) = glyph {
            <button
                type="button"
                popovertarget=(&id)
                aria-label=(label)
                title=(label)
                class=(ICON_BUTTON)
            >
                icon(data: glyph, attrs: attributes! { class="size-icon" })
            </button>
        } else {
            <button type="button" popovertarget=(&id) class=(QUIET)>(label)</button>
        }
        <div
            id=(&id)
            popover="auto"
            role="alertdialog"
            aria-label=(label)
            class=(class!(MENU_BOX, "menu-end w-72 px-edge py-gutter"))
        >
            <p class="text-sm">(question)</p>
            <form
                method="post"
                action=(action)
                class=(class!(
                    "mt-gutter flex justify-end gap-gutter",
                    form.remove("class"),
                ))
                (form)
            >
                (child)
                <button
                    type="button"
                    popovertarget=(&id)
                    popovertargetaction="hide"
                    class=(SECONDARY_BUTTON)
                >
                    "Cancel"
                </button>
                <button type="submit" class=(if danger { DANGER } else { BUTTON })>
                    (label)
                </button>
            </form>
        </div>
    })
}

/// Copies `value` to the clipboard, and says so for a moment (console.js).
#[component]
pub async fn copy_button(cx: &Cx, value: &str, label: &str) -> Result<impl View> {
    Ok(view! {
        <button
            type="button"
            data-copy=(value)
            aria-label=(label)
            title=(label)
            class="relative inline-flex h-control shrink-0 cursor-pointer items-center gap-1.5 rounded-sm px-2 text-sm text-muted-foreground hover:bg-accent hover:text-foreground"
        >
            icon(data: COPY, attrs: attributes! { class="size-icon" })
            <span
                data-copied=""
                role="status"
                hidden=""
                class="absolute right-0 top-full z-10 mt-1 w-max max-w-64 rounded-sm bg-popover p-2 text-left text-meta text-popover-foreground shadow-surface"
            >
                "Copied"
            </span>
        </button>
    })
}

/// Says a list is cut short and how to reach the rest; nothing while it is
/// whole.
#[component]
pub async fn cut_short(cx: &Cx, shown: usize, total: usize) -> Result<impl View> {
    Ok(view! {
        if total > shown {
            <p class="text-sm text-muted-foreground">
                "Showing "
                (shown)
                " of "
                (total)
                ". Search by name or email to find someone."
            </p>
        }
    })
}

/// A settings page's ID card: the id, and a button that copies it.
#[component]
pub async fn id_card(
    cx: &Cx,
    title: &'static str,
    copy: &'static str,
    id: String,
) -> Result<impl View> {
    Ok(view! {
        section_card(
            title: title,
            setting: true,
            description: "For support, and anything that needs to name it exactly.",
            <div class="flex items-center gap-1">
                <code class="min-w-0 wrap-anywhere">(&id)</code>
                copy_button(value: &id, label: copy)
            </div>
        )
    })
}

/// A list's search: a form that asks its own page (`action`) again for the
/// rows holding what is typed.
#[component]
pub async fn list_search(cx: &Cx, action: String, label: &'static str) -> Result<impl View> {
    let search = links::search(cx)?;
    Ok(view! {
        <form
            method="get"
            action=(&action)
            role="search"
            class="flex items-center gap-gutter"
        >
            <input
                type="search"
                name="q"
                value=(search)
                autocomplete="off"
                placeholder="Search by name or email"
                aria-label=(label)
                class=(class!(INPUT, "min-w-0 sm:max-w-sm"))
            >
            <button type="submit" class=(SECONDARY_BUTTON)>"Search"</button>
            if !search.is_empty() {
                <a (links::nav(cx, action.clone())) class=(QUIET)>"Clear"</a>
            }
        </form>
    })
}

/// The title and its buttons share a row, which stays at the top of the
/// screen (`top-row.css`). Buttons with no room beside the title go below it.
#[component]
pub async fn page_header(
    cx: &Cx,
    title: &str,
    #[default]
    #[into]
    description: Option<&str>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        // Its parts join the page's column: the row stays, the rest scrolls.
        <div class="page-heading contents">
            <div class="title-row flex min-w-0 flex-wrap items-center gap-gutter">
                <h1
                    class="min-w-0 flex-auto text-2xl font-medium tracking-[-0.03em] text-balance wrap-anywhere"
                >
                    (title)
                </h1>
                <div class="flex flex-wrap items-center gap-gutter empty:hidden">
                    (child)
                </div>
            </div>
            if let Some(description) = description {
                <p
                    class="max-w-[68ch] text-reading text-pretty wrap-anywhere text-muted-foreground"
                >
                    (description)
                </p>
            }
        </div>
    })
}

/// A settings page's Name card: the name (as typed, after a refusal), saved
/// with the `rename` intent.
#[component]
pub async fn rename_card(
    cx: &Cx,
    label: &'static str,
    description: &'static str,
    name: &str,
) -> Result<impl View> {
    let name = typed(cx, "name").unwrap_or(name);
    Ok(view! {
        section_card(
            title: "Name",
            setting: true,
            description: description,
            <form method="post" class=(SETTING_FORM)>
                <input type="hidden" name="intent" value="rename">
                <input
                    type="text"
                    name="name"
                    required=""
                    maxlength=(name_maxlength())
                    value=(name)
                    aria-label=(label)
                    class=(INPUT)
                >
                <button type="submit" class=(BUTTON)>"Save"</button>
            </form>
            field_notice(field: "name")
            if matches!(notice(cx), Some(Notice::Saved)) {
                form_notice()
            }
        )
    })
}

/// A role, as the switcher and lists show it; `data-role` names it for the
/// browser suite, whatever the badge's text or place.
#[component]
pub async fn role_badge(cx: &Cx, role: Role) -> Result<impl View> {
    Ok(view! { <span data-role=(role.as_str()) class=(BADGE)>(role.as_str())</span> })
}

/// Tables scroll within the card gutter so header and row dividers line up with the outer cells.
#[component]
pub async fn table_card(cx: &Cx, #[default] access: bool, child: Child<'_>) -> Result<impl View> {
    Ok(view! {
        <div class=(class!(CARD, "px-inset"))>
            <div class="relative overflow-x-auto">
                <table
                    class=(class!(
                        "w-full text-sm [&_tr>:first-child]:ps-0 [&_tr>:last-child]:pe-0",
                        "access-table" if access,
                    ))
                >
                    (child)
                </table>
            </div>
        </div>
    })
}

/// Short settings can sit beside their description. Longer sections
/// keep the whole width for their content.
#[component]
pub async fn section_card(
    cx: &Cx,
    title: &'static str,
    #[default]
    #[into]
    description: Option<&str>,
    #[default] danger: bool,
    #[default] setting: bool,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <section
            class=(class!(
                CARD,
                "grid min-w-0 grid-cols-1 gap-4 p-inset",
                "@min-[44rem]:grid-cols-[minmax(0,2fr)_minmax(0,3fr)] @min-[44rem]:items-center @min-[44rem]:gap-8" if setting,
            ))
        >
            <div class="grid min-w-0 gap-1 wrap-anywhere">
                <h2 class=(class!("text-section", "text-destructive" if danger))>
                    (title)
                </h2>
                if let Some(description) = description {
                    <p class="max-w-[68ch] text-sm text-pretty text-muted-foreground">
                        (description)
                    </p>
                }
            </div>
            <div
                class=(class!(
                    "grid min-w-0 grid-cols-1 gap-4 text-sm",
                    "border-t pt-4" if !setting,
                    "border-destructive/20" if danger else "border-border",
                ))
            >
                (child)
            </div>
        </section>
    })
}

/// The same short ID on Devices and Privacy distinguishes identical clients.
#[component]
pub async fn device_label(cx: &Cx, device: &Device, user_agent: Option<&str>) -> Result<impl View> {
    let id = device.id.to_string();
    Ok(view! {
        <span
            class="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 @min-[52rem]:min-w-48"
        >
            <bdi class="font-medium wrap-anywhere">
                (device.name.as_deref().unwrap_or("Device"))
            </bdi>
            <code class="text-muted-foreground" title=(&id)>(&id[..8])</code>
        </span>
        <span class="text-meta text-muted-foreground">
            (cli_name(user_agent).unwrap_or_else(|| "Unknown client".to_owned()))
        </span>
    })
}

/// One of the server's instants (`2026-11-08T05:30:00Z`, `telmoni_types::dto`),
/// in the browser's own zone when local time is on (console.js), in UTC
/// otherwise; `date_only` shows just the day of that moment.
#[component]
pub async fn utc_time(cx: &Cx, at: &str, #[default] date_only: bool) -> Result<impl View> {
    let (day, time) = at.split_once('T').unwrap_or((at, ""));
    Ok(view! {
        <time datetime=(at) data-local=(if date_only { "date" } else { "" })>
            (day)
            if !date_only {
                " "
                (time.get(..5).unwrap_or_default())
                " UTC"
            }
        </time>
    })
}

/// A form's own id, sent with it: the server acts on a form sent twice once.
#[component]
pub async fn request_field(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <input type="hidden" name="request" value=(RequestId::generate().to_string())>
    })
}
