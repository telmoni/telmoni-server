//! Choices kept in a cookie, and the switches that make them: segments
//! on pages, rows in the account menu.

use topcoat::{
    Result,
    context::Cx,
    cookie::{Cookies, cookies},
    icon::{IconData, icon},
    runtime::Event,
    view::{Attributes, Child, StaticClass, View, attributes, class, component, view},
};

use super::{
    classes::MUTED_ICON,
    icons::{CHECK, CHEVRON_RIGHT, MONITOR, MOON, SQUARE, SQUARE_ROUND_CORNER, SUN},
    menu::{MENU_BOX, MENU_ITEM, MENU_LABEL, MENU_SEPARATOR},
};
use crate::{
    app::preferences::remember_preference,
    links::{self},
};

const SEGMENT: StaticClass = class!(
    "inline-flex size-control items-center justify-center rounded-none border-0 text-muted-foreground transition-colors hover:text-foreground aria-pressed:bg-secondary aria-pressed:text-foreground"
);

const CORNERS: &[Segment] = &[
    Segment {
        value: Corners::Rounded.as_str(),
        name: "Rounded",
        title: "Rounded corners",
        glyph: SQUARE_ROUND_CORNER,
        class: Corners::Rounded.class(),
    },
    Segment {
        value: Corners::Sharp.as_str(),
        name: "Sharp",
        title: "Sharp corners",
        glyph: SQUARE,
        class: Corners::Sharp.class(),
    },
];

const THEMES: &[Segment] = &[
    Segment {
        value: Theme::System.as_str(),
        name: "System",
        title: "System theme",
        glyph: MONITOR,
        class: Theme::System.class(),
    },
    Segment {
        value: Theme::Light.as_str(),
        name: "Light",
        title: "Light theme",
        glyph: SUN,
        class: Theme::Light.class(),
    },
    Segment {
        value: Theme::Dark.as_str(),
        name: "Dark",
        title: "Dark theme",
        glyph: MOON,
        class: Theme::Dark.class(),
    },
];

/// A choice kept in a cookie, as an enum of its values, with the form field
/// that saves it and its cookie. The first value is the default, and stands
/// for a cookie holding anything it does not offer.
macro_rules! preference {
    (
        $(#[$doc:meta])*
        $name:ident: $field:literal in $cookie:literal {
            $($variant:ident = $value:literal),+ $(,)?
        }
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const FIELD: &'static str = $field;
            pub const COOKIE: &'static str = $cookie;
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $value),+
                }
            }

            /// This browser's choice.
            pub fn saved(cx: &Cx) -> Self {
                cookies(cx)
                    .get(Self::COOKIE)
                    .and_then(|c| c.value().parse().ok())
                    .unwrap_or(Self::ALL[0])
            }
        }

        impl std::str::FromStr for $name {
            type Err = ();

            fn from_str(s: &str) -> std::result::Result<Self, ()> {
                Self::ALL.iter().copied().find(|v| v.as_str() == s).ok_or(())
            }
        }
    };
}

preference!(
    Corners: "corners" in "telmoni_corners" {
        Rounded = "rounded",
        Sharp = "sharp",
    }
);

impl Corners {
    /// The root element's class for it.
    pub const fn class(self) -> Option<&'static str> {
        match self {
            Self::Rounded => None,
            Self::Sharp => Some("theme-sharp"),
        }
    }
}

preference!(
    /// Single-letter keyboard shortcuts.
    LetterKeys: "letter_keys" in "telmoni_letter_keys" {
        On = "on",
        Off = "off",
    }
);

preference!(
    /// Times shown in the browser's zone rather than UTC.
    LocalTime: "local_time" in "telmoni_local_time" {
        On = "on",
        Off = "off",
    }
);

preference!(
    /// The console's rail: open, or closed to its icons.
    Nav: "nav" in "telmoni_nav" {
        Expanded = "expanded",
        Collapsed = "collapsed",
    }
);

preference!(
    /// The colours: the browser's own light or dark, or one chosen.
    Theme: "theme" in "telmoni_theme" {
        System = "system",
        Light = "light",
        Dark = "dark",
    }
);

impl Theme {
    /// The root element's class for it; none follows the browser.
    pub const fn class(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Light => Some("light"),
            Self::Dark => Some("dark"),
        }
    }
}

/// One segment of a switch: its value, its words, its glyph, and the class
/// it puts on the root element.
struct Segment {
    value: &'static str,
    /// Its name where the choice is already named, as in the Appearance submenu.
    name: &'static str,
    title: &'static str,
    glyph: IconData,
    class: Option<&'static str>,
}

/// A choice its switches offer: what it is called, its form field, its
/// segments, and what this browser has chosen.
struct Choice {
    label: &'static str,
    field: &'static str,
    options: &'static [Segment],
    saved: fn(&Cx) -> &'static str,
}

const CORNERS_CHOICE: Choice = Choice {
    label: "Corners",
    field: Corners::FIELD,
    options: CORNERS,
    saved: |cx| Corners::saved(cx).as_str(),
};

const THEME_CHOICE: Choice = Choice {
    label: "Theme",
    field: Theme::FIELD,
    options: THEMES,
    saved: |cx| Theme::saved(cx).as_str(),
};

#[component]
pub async fn corners_toggle(cx: &Cx) -> Result<impl View> {
    Ok(view! { segmented(choice: &CORNERS_CHOICE) })
}

#[component]
pub async fn theme_toggle(cx: &Cx) -> Result<impl View> {
    Ok(view! { segmented(choice: &THEME_CHOICE) })
}

/// The account menu's Appearance row and the submenu it opens against the
/// menu: when the mouse points at the row (console.js), or on a press. The
/// submenu holds the look's two choices, the theme and the corners.
#[component]
pub(super) async fn appearance_menu(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <button
            type="button"
            popovertarget="appearance-menu"
            popovertargetaction="show"
            data-submenu=""
            class=(MENU_ITEM)
        >
            icon(data: SUN, attrs: attributes! { class=(MUTED_ICON) })
            "Appearance"
            icon(
                data: CHEVRON_RIGHT,
                attrs: attributes! { class=(class!(MUTED_ICON, "ml-auto")) }
            )
        </button>
        <div
            id="appearance-menu"
            popover="auto"
            class=(class!(MENU_BOX, "submenu w-max"))
        >
            menu_choice(choice: &THEME_CHOICE)
            <div class=(MENU_SEPARATOR)></div>
            menu_choice(choice: &CORNERS_CHOICE)
        </div>
    })
}

/// One choice across touching segments. In the browser a press changes the
/// page at once (the root element's class, console.js) and saves the choice
/// in the background, with no reload. Without JavaScript each segment is a
/// submit button of a small form that saves it in a cookie and comes back.
#[component]
async fn segmented(cx: &Cx, choice: &'static Choice) -> Result<impl View> {
    let current = (choice.saved)(cx);
    Ok(view! {
        choice_form(
            choice: choice,
            form: attributes! {
                class="flex w-fit shrink-0 items-center overflow-hidden rounded-full border border-border"
                role="group"
            },
            #[key(segment.value)]
            for segment in choice.options {
                choice_button(
                    field: choice.field,
                    segment: segment,
                    current: current,
                    button: attributes! {
                        aria-label=(segment.title)
                        title=(segment.title)
                        class=(SEGMENT)
                    },
                    icon(
                        data: segment.glyph.clone(),
                        attrs: attributes! { class="size-icon" }
                    )
                )
            }
        )
    })
}

/// One choice as a menu's rows under its label, ticked where chosen: a switch
/// like [`segmented`], so the page takes a press at once and every switch
/// shows it; without JavaScript each row submits.
#[component]
async fn menu_choice(cx: &Cx, choice: &'static Choice) -> Result<impl View> {
    let current = (choice.saved)(cx);
    Ok(view! {
        choice_form(
            choice: choice,
            <p class=(MENU_LABEL)>(choice.label)</p>
            #[key(segment.value)]
            for segment in choice.options {
                choice_button(
                    field: choice.field,
                    segment: segment,
                    current: current,
                    button: attributes! { class=(class!(MENU_ITEM, "group")) },
                    icon(
                        data: segment.glyph.clone(),
                        attrs: attributes! { class=(MUTED_ICON) }
                    )
                    (segment.name)
                    icon(
                        data: CHECK,
                        attrs: attributes! {
                            class="invisible ml-auto size-icon shrink-0 group-aria-pressed:visible"
                        }
                    )
                )
            }
        )
    })
}

/// A switch's form, which saves the choice and comes back to this page.
/// console.js shows a choice on the page and on every switch for it (by
/// `data-preference`), so a page with two switches keeps them agreed.
#[component]
async fn choice_form(
    cx: &Cx,
    choice: &'static Choice,
    #[default] form: Attributes,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <form
            method="post"
            action=(links::preferences(cx))
            data-preference=(choice.field)
            aria-label=(choice.label)
            (form)
        >
            <input type="hidden" name="return_to" value=(links::here(cx))>
            (child)
        </form>
    })
}

/// One segment of a switch: a submit button, pressed when chosen, which in
/// the browser saves the choice in the background instead.
#[component]
async fn choice_button(
    cx: &Cx,
    field: &'static str,
    segment: &'static Segment,
    current: &'static str,
    #[default] button: Attributes,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    let value = segment.value;
    Ok(view! {
        <button
            type="submit"
            name=(field)
            value=(value)
            data-root-class=(segment.class)
            aria-pressed=(if current == value { "true" } else { "false" })
            @click=$(async |e: Event| {
                e.prevent_default();
                remember_preference(field.to_owned(), value.to_owned()).await;
            })
            (button)
        >
            (child)
        </button>
    })
}
