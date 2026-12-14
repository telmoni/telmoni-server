//! What a workspace or a person may be called.

use crate::Error;

pub const MAX_LEN: usize = 80;
/// The most characters in one memory or evaluation label.
pub const LABEL_LEN: usize = 200;

/// A character that reorders or hides the text around it: bidi controls,
/// zero-width and invisible marks, tags. The joiners U+200C and U+200D are
/// not: they spell Persian words and emoji.
#[must_use]
pub fn hidden(c: char) -> bool {
    matches!(c,
        '\u{061c}'
        | '\u{200b}'
        | '\u{200e}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206f}'
        | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e007f}')
}

/// Whitespace, a blank braille cell and Unicode Default_Ignorable_Code_Point characters
/// can be meaningful within a name, but cannot supply its visible content.
fn blank(c: char) -> bool {
    c.is_whitespace()
        || matches!(c,
        '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}'..='\u{1160}'
        | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fff8}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// Whether a name contains a character other than spacing, invisible marks or controls.
#[must_use]
pub fn visible(name: &str) -> bool {
    name.chars()
        .any(|c| !blank(c) && !c.is_control() && !hidden(c))
}

/// `name` set apart in running text (U+2068 … U+2069), so a name written
/// right to left, or a stray mark in it, cannot turn the words around it. In
/// markup, `<bdi>` does the same.
#[must_use]
pub fn isolate(name: &str) -> String {
    format!("\u{2068}{name}\u{2069}")
}

/// A name someone gives what others see (a workspace): [`tidy`], and
/// refused when it holds a listed word, spaced out or spelled with digits as
/// well.
pub fn clean(raw: &str) -> Result<String, Error> {
    let name = tidy(raw)?;
    if names_a_blocked_word(&name) {
        return Err(Error::Invalid(
            "That name contains a word that is not allowed.".into(),
        ));
    }
    Ok(name)
}

/// Trim a name and check its form: not empty, not over [`MAX_LEN`]
/// characters, no control or [`hidden`] characters. Alone only for a
/// person's own name (a real surname can read as a listed word) or a
/// provider's. Returns it as stored.
pub fn tidy(raw: &str) -> Result<String, Error> {
    let name = raw.trim();
    if !visible(name) {
        return Err(Error::Invalid("Give it a name.".into()));
    }
    line("A name", name, MAX_LEN)?;
    Ok(name.to_owned())
}

pub(crate) fn label(what: &str, text: &str) -> Result<(), Error> {
    line(what, text, LABEL_LEN)
}

/// One line others will read, kept as sent: something to see, at most `max`
/// characters, and nothing that hides or turns the text. `what` names it.
pub(crate) fn line(what: &str, text: &str, max: usize) -> Result<(), Error> {
    if !visible(text) {
        return Err(Error::Invalid(format!("{what} cannot be empty.")));
    }
    if text.chars().count() > max {
        return Err(Error::Invalid(format!(
            "{what} may be at most {max} characters."
        )));
    }
    if text.chars().any(|c| c.is_control() || hidden(c)) {
        return Err(Error::Invalid(format!(
            "{what} cannot hold control characters or invisible marks."
        )));
    }
    Ok(())
}

/// Words no name given here may hold ([`clean`]).
const BLOCKED: &[&str] = &[
    "arsehole",
    "arseholes",
    "asshole",
    "assholes",
    "beaner",
    "beaners",
    "bitch",
    "bitches",
    "bullshit",
    "chink",
    "chinks",
    "cocksucker",
    "cocksuckers",
    "cunt",
    "cunts",
    "dickhead",
    "dickheads",
    "fag",
    "faggot",
    "faggots",
    "fags",
    "fuck",
    "fucked",
    "fucker",
    "fuckers",
    "fuckface",
    "fuckin",
    "fucking",
    "fuckoff",
    "fucks",
    "fuckyou",
    "gook",
    "gooks",
    "jizz",
    "kaffir",
    "kike",
    "kikes",
    "motherfucker",
    "motherfuckers",
    "motherfucking",
    "nigga",
    "niggas",
    "niggaz",
    "nigger",
    "niggers",
    "paki",
    "pakis",
    "raghead",
    "ragheads",
    "retarded",
    "shit",
    "shithead",
    "shitheads",
    "shithole",
    "shits",
    "shitting",
    "shitty",
    "slut",
    "sluts",
    "spic",
    "spics",
    "towelhead",
    "towelheads",
    "trannies",
    "tranny",
    "twat",
    "twats",
    "wanker",
    "wankers",
    "wetback",
    "wetbacks",
    "whore",
    "whores",
];

/// Whether `name` holds a [`BLOCKED`] word, read as [`spell`] spells it.
fn names_a_blocked_word(name: &str) -> bool {
    offends(&spell(name))
}

/// A [`BLOCKED`] word stays blocked across runs, with digits for letters,
/// or before the digits a name may end in.
fn offends(spelled: &str) -> bool {
    let runs: Vec<&str> = spelled.split('-').collect();
    let numbered = runs
        .iter()
        .rev()
        .take_while(|run| run.bytes().all(|b| b.is_ascii_digit()))
        .count();
    let unnumbered = runs
        .get(..runs.len().saturating_sub(numbered))
        .unwrap_or_default();
    let mut words = vec![runs.concat(), unnumbered.concat()];
    words.extend(runs.iter().map(|run| (*run).to_owned()));
    words.extend(spelled_apart(&runs));
    words.extend(spelled_apart(unnumbered));
    words
        .iter()
        .any(|word| BLOCKED.iter().any(|blocked| reads_as(word, blocked)))
}

/// Each stretch of two or more single-letter runs in `runs`, joined: the word
/// they spell apart (`my-f-u-c-k`). A digit counts as a letter here, since one
/// stands in for a letter in a stretch as in a word (`s-h-1-t`).
fn spelled_apart(runs: &[&str]) -> Vec<String> {
    let mut stretches = Vec::new();
    let mut letters = String::new();
    for run in runs {
        if run.len() == 1 {
            letters.push_str(run);
        } else if letters.len() > 1 {
            stretches.push(std::mem::take(&mut letters));
        } else {
            letters.clear();
        }
    }
    if letters.len() > 1 {
        stretches.push(letters);
    }
    stretches
}

/// Whether `word` spells `blocked`, letter for letter, or with a digit in the
/// place of the letter it stands in for — a one for an `i` or an `l`, each in
/// its own place (`bu11sh1t`). A word mostly of digits is a number rather than
/// a word in disguise (`600k`, `n1994`), so its digits stay digits.
fn reads_as(word: &str, blocked: &str) -> bool {
    if word.len() != blocked.len() {
        return false;
    }
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let disguised = digits.saturating_mul(2) <= word.len();
    word.bytes().zip(blocked.bytes()).all(|(w, b)| {
        w == b
            || (disguised
                && match w {
                    b'0' => b == b'o',
                    b'1' => b == b'i' || b == b'l',
                    b'3' => b == b'e',
                    b'4' => b == b'a',
                    b'5' => b == b's',
                    b'6' | b'9' => b == b'g',
                    b'7' => b == b't',
                    b'8' => b == b'b',
                    _ => false,
                })
    })
}

/// A name as the check reads it, whole: lowercased, its accents folded, and
/// each run of anything else one hyphen; empty when nothing usable is left.
fn spell(name: &str) -> String {
    let mut spelled = String::new();
    let mut gap = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        let mut ascii = [0u8; 4];
        let piece: &str = if c.is_ascii_alphanumeric() {
            c.encode_utf8(&mut ascii)
        } else if let Some(folded) = fold(c) {
            folded
        } else if is_silent(c) {
            continue;
        } else {
            gap = true;
            continue;
        };
        if gap && !spelled.is_empty() {
            spelled.push('-');
        }
        gap = false;
        spelled.push_str(piece);
    }
    spelled
}

/// What a Latin letter with a mark reads as; ligatures and the sharp s spell
/// themselves out. Lowercase only: [`spell`] lowercases first.
fn fold(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' => "t",
        'þ' => "th",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

/// Characters that vanish rather than split a word: apostrophes, so
/// "Ada's Lab" reads `adas-lab`, and the combining marks lowercasing can leave
/// behind (`İ` lowercases to `i` and a dot above).
fn is_silent(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '\u{2bc}' | '\u{300}'..='\u{36f}')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed, not empty, at most eighty characters, no control characters.
    #[test]
    fn cleans() {
        assert_eq!(clean("  Acme  ").unwrap(), "Acme");
        assert!(clean("   ").is_err());
        assert!(clean(&"a".repeat(81)).is_err());
        assert!(clean("a\nb").is_err());
        assert!(clean(&"é".repeat(80)).is_ok());
    }

    /// Names refuse hidden and reordering marks while preserving joiners used in words and emoji.
    #[test]
    fn refuses_hidden_and_reordering_marks() {
        for mark in [
            '\u{061c}',
            '\u{200b}',
            '\u{200e}',
            '\u{200f}',
            '\u{202a}',
            '\u{202e}',
            '\u{2060}',
            '\u{2066}',
            '\u{2069}',
            '\u{206f}',
            '\u{feff}',
            '\u{fffb}',
            '\u{e0001}',
            '\u{e007f}',
        ] {
            assert!(clean(&format!("Acme{mark}")).is_err(), "{mark:?}");
        }
        assert!(clean("\u{200b}").is_err());
        assert_eq!(clean("می\u{200c}خواهم").unwrap(), "می\u{200c}خواهم");
        assert!(clean("👩\u{200d}💻 team").is_ok());
    }

    /// A label must still have visible content after joiners, selectors and spacing.
    #[test]
    fn a_name_needs_visible_content() {
        assert!(!visible("\0\u{fff9}"));
        assert!(tidy("\u{301}").is_ok());
        for name in [
            "\u{200c} \u{200d}",
            "\u{ad}",
            "\u{2800}",
            "\u{3164}",
            "\u{34f}",
            "\u{fe0f}",
            "\u{ffa0}",
            "\u{e0100}",
        ] {
            assert_eq!(tidy(name), Err(Error::Invalid("Give it a name.".into())));
        }
        assert_eq!(tidy("✈\u{fe0f}").unwrap(), "✈\u{fe0f}");
    }

    /// A listed word is refused however it is written, far into a long name
    /// too; a word that only contains one, or a name not chosen here
    /// (`tidy`), is not.
    #[test]
    fn refuses_listed_words_in_a_given_name() {
        let refused = Err(Error::Invalid(
            "That name contains a word that is not allowed.".into(),
        ));
        let far_in = format!("{} shit", "a".repeat(50));
        for bad in [
            "whore",
            "  WH0RE  ",
            "Big Shit Energy",
            "f u c k",
            "s-h-1-t",
            "Bull Shit",
            "Shït",
            "Ada's whores",
            &far_in,
        ] {
            assert_eq!(clean(bad), refused, "{bad:?}");
            assert_eq!(tidy(bad).unwrap(), bad.trim(), "{bad:?}");
        }
        for fine in [
            "Scunthorpe",
            "Shitake",
            "Classic assessment",
            "Essex",
            "李明",
            "600k",
        ] {
            assert_eq!(clean(fine).unwrap(), fine);
        }
    }

    /// The browser limit leaves room for eighty characters that each need two UTF-16 units.
    #[test]
    fn counts_characters_not_units() {
        let astral = format!("{}ab", "😀".repeat(78));
        assert_eq!(astral.encode_utf16().count(), 158);
        assert!(clean(&astral).is_ok());
        assert!(clean(&"😀".repeat(81)).is_err());
        assert!("😀".repeat(MAX_LEN).encode_utf16().count() <= 2 * MAX_LEN);
    }

    /// Marked Latin letters fold to plain ones; apostrophes and stray marks vanish.
    #[test]
    fn marked_letters_fold_and_apostrophes_vanish() {
        for (name, expected) in [
            ("Müller GmbH", "muller-gmbh"),
            ("Ærø Straße", "aero-strasse"),
            ("Ada's Lab", "adas-lab"),
            ("İstanbul", "istanbul"),
        ] {
            assert_eq!(spell(name), expected);
        }
    }

    /// A listed word is found in any case, spelled apart or with digits; a
    /// word that only contains one is not.
    #[test]
    fn names_holding_a_listed_word_are_found() {
        for name in ["sh1t", "my-f-u-c-k", "FUCK"] {
            assert!(names_a_blocked_word(name), "{name}");
        }
        for name in ["Scunthorpe", "assessment", "Dickens"] {
            assert!(!names_a_blocked_word(name), "{name}");
        }
    }

    /// The filter's documented disguises are caught, and numbers stay numbers.
    #[test]
    fn offensive_words_are_caught_in_disguise() {
        for spelled in [
            "fuck",
            "acme-shit-2",
            "f-u-c-k",
            "f-u-c-k-2",
            "my-f-u-c-k",
            "my-f-u-c-k-2",
            "s-h-1-t",
            "sh1t",
            "5lut",
            "bu11sh1t",
        ] {
            assert!(offends(spelled), "{spelled}");
        }
        for spelled in [
            "600k",
            "n1994",
            "scunthorpe",
            "assessment",
            "shitake",
            "f-u-n-k",
            "acme-2",
        ] {
            assert!(!offends(spelled), "{spelled}");
        }
        assert!(names_a_blocked_word("sh1t"));
        assert!(names_a_blocked_word("my-f-u-c-k-2"));
    }
}
