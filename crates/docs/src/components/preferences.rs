//! The look's two switches, theme and corners. A choice is kept in this
//! browser and put on the page before it is drawn (docs.js), so the switches
//! need its script: without it they stay hidden, and the page follows the
//! browser's own light or dark.

use topcoat::{
    Result,
    context::Cx,
    icon::{IconData, icon},
    view::{StaticClass, View, attributes, class, component, view},
};

use super::{
    classes::{DOCS_IDLE, DOCS_ROW},
    icons::{CHECK, MONITOR, MOON, SQUARE, SQUARE_ROUND_CORNER, SUN},
};

const SEGMENT: StaticClass = class!(
    "inline-flex h-full w-control items-center justify-center rounded-none border-0 text-muted-foreground transition-colors hover:text-foreground aria-pressed:bg-secondary aria-pressed:text-foreground"
);

/// The first segment of each switch is the default.
struct Segment {
    value: &'static str,
    name: &'static str,
    title: &'static str,
    glyph: IconData,
}

const CORNERS: &[Segment] = &[
    Segment {
        value: "rounded",
        name: "Rounded",
        title: "Rounded corners",
        glyph: SQUARE_ROUND_CORNER,
    },
    Segment {
        value: "sharp",
        name: "Sharp",
        title: "Sharp corners",
        glyph: SQUARE,
    },
];

const THEMES: &[Segment] = &[
    Segment {
        value: "system",
        name: "System",
        title: "System theme",
        glyph: MONITOR,
    },
    Segment {
        value: "light",
        name: "Light",
        title: "Light theme",
        glyph: SUN,
    },
    Segment {
        value: "dark",
        name: "Dark",
        title: "Dark theme",
        glyph: MOON,
    },
];

/// The Site menu and footer offer the same choices in the same order.
const PREFERENCES: [(&str, &str, &[Segment]); 2] =
    [("theme", "Theme", THEMES), ("corners", "Corners", CORNERS)];

#[component]
pub(super) async fn appearance_choices(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        #[key(field)]
        for (field, label, options) in PREFERENCES {
            <div role="group" aria-label=(label) data-preference=(field) hidden="">
                <p
                    class="px-2 py-1 text-[0.8125rem] leading-[1.125rem] text-muted-foreground"
                >
                    (label)
                </p>
                #[key(segment.value)]
                for (n, segment) in options.iter().enumerate() {
                    <button
                        type="button"
                        value=(segment.value)
                        aria-pressed=(if n == 0 { "true" } else { "false" })
                        class=(class!(DOCS_ROW, DOCS_IDLE, "group"))
                    >
                        icon(
                            data: segment.glyph.clone(),
                            attrs: attributes! { class="size-icon shrink-0" }
                        )
                        (segment.name)
                        icon(
                            data: CHECK,
                            attrs: attributes! {
                                class="invisible ml-auto size-icon shrink-0 group-aria-pressed:visible"
                            }
                        )
                    </button>
                }
            </div>
        }
    })
}

/// The footer uses segmented buttons for the same preferences.
#[component]
pub(super) async fn appearance_switches(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        #[key(field)]
        for (field, label, options) in PREFERENCES {
            <div
                role="group"
                aria-label=(label)
                data-preference=(field)
                hidden=""
                class="flex h-control w-fit shrink-0 items-center overflow-hidden rounded-sm border border-border"
            >
                #[key(segment.value)]
                for (n, segment) in options.iter().enumerate() {
                    <button
                        type="button"
                        value=(segment.value)
                        aria-pressed=(if n == 0 { "true" } else { "false" })
                        aria-label=(segment.title)
                        title=(segment.title)
                        class=(SEGMENT)
                    >
                        icon(
                            data: segment.glyph.clone(),
                            attrs: attributes! { class="size-icon" }
                        )
                    </button>
                }
            </div>
        }
    })
}
