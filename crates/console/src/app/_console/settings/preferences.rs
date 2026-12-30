//! `/settings/preferences`: how the console looks and answers, kept in this
//! browser (cookies; `app/preferences.rs` saves them).

use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::page,
    view::{View, component, view},
};

use crate::{
    components::{
        CHOICE, LetterKeys, LocalTime, corners_toggle, page_header, section_card, theme_toggle,
    },
    links,
};

/// An on and off choice, as touching buttons of a form that saves the pressed
/// one (`values`: on's, then off's); unlike a switch it takes effect on the
/// next page.
#[component]
async fn choice(
    cx: &Cx,
    label: &'static str,
    field: &'static str,
    values: [&'static str; 2],
    on: bool,
    yes: &'static str,
    no: &'static str,
) -> Result<impl View> {
    Ok(view! {
        <form
            method="post"
            action=(links::preferences(cx))
            role="group"
            aria-label=(label)
            class="flex w-fit items-center overflow-hidden rounded-sm border border-border"
        >
            <input type="hidden" name="return_to" value=(links::here(cx))>
            <button
                type="submit"
                name=(field)
                value=(values[0])
                aria-pressed=(if on { "true" } else { "false" })
                class=(CHOICE)
            >
                (yes)
            </button>
            <button
                type="submit"
                name=(field)
                value=(values[1])
                aria-pressed=(if on { "false" } else { "true" })
                class=(CHOICE)
            >
                (no)
            </button>
        </form>
    })
}

#[page(with(Metadata::new().title("Preferences · Settings · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        page_header(title: "Preferences")
        section_card(
            setting: true,
            title: "Appearance",
            description: "The theme, and whether corners are rounded or sharp.",
            <div class="flex flex-wrap items-center gap-gutter">
                theme_toggle()
                corners_toggle()
            </div>
        )
        section_card(
            setting: true,
            title: "Keyboard shortcuts",
            description: "Single keys: ? for the list, g then a letter for a page. ⌘K search works either way.",
            choice(
                label: "Single-letter shortcuts",
                field: LetterKeys::FIELD,
                values: [LetterKeys::On.as_str(), LetterKeys::Off.as_str()],
                on: LetterKeys::saved(cx) == LetterKeys::On,
                yes: "On",
                no: "Off"
            )
        )
        section_card(
            setting: true,
            title: "Times",
            description: "Show times in this browser's time zone, or in UTC.",
            choice(
                label: "Time zone",
                field: LocalTime::FIELD,
                values: [LocalTime::On.as_str(), LocalTime::Off.as_str()],
                on: LocalTime::saved(cx) == LocalTime::On,
                yes: "My time zone",
                no: "UTC"
            )
        )
    })
}
