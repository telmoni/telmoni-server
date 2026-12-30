//! Wording and form limits: times ago, expiries, browsers and the CLI by
//! their User-Agent, and a name field's length.

/// Every `std::env::consts::ARCH` and `OS` Rust lists: all the CLI can say it
/// runs on, so nothing else a client says is shown.
const CLI_ARCHITECTURES: &[&str] = &[
    "aarch64",
    "arm",
    "csky",
    "hexagon",
    "loongarch32",
    "loongarch64",
    "m68k",
    "mips",
    "mips32r6",
    "mips64",
    "mips64r6",
    "powerpc",
    "powerpc64",
    "riscv32",
    "riscv64",
    "s390x",
    "sparc",
    "sparc64",
    "x86",
    "x86_64",
];
const CLI_SYSTEMS: &[&str] = &[
    "aix",
    "android",
    "apple",
    "dragonfly",
    "emscripten",
    "espidf",
    "fortanix",
    "freebsd",
    "fuchsia",
    "haiku",
    "hermit",
    "horizon",
    "hurd",
    "illumos",
    "ios",
    "l4re",
    "linux",
    "macos",
    "netbsd",
    "nto",
    "openbsd",
    "qnx",
    "redox",
    "solaris",
    "solid_asp3",
    "tvos",
    "uefi",
    "vexos",
    "visionos",
    "vita",
    "vxworks",
    "wasi",
    "watchos",
    "windows",
    "xous",
];

/// How long ago something was, from its seconds, in words.
#[must_use]
pub fn ago(seconds: i64) -> String {
    match seconds {
        ..60 => "less than a minute ago".to_owned(),
        60..120 => "a minute ago".to_owned(),
        120..3_600 => format!("{} minutes ago", seconds / 60),
        3_600..7_200 => "an hour ago".to_owned(),
        7_200..86_400 => format!("{} hours ago", seconds / 3_600),
        86_400..172_800 => "a day ago".to_owned(),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// A browser's User-Agent in a few words: "Firefox on Linux".
#[must_use]
pub fn browser_name(user_agent: Option<&str>) -> String {
    let Some(ua) = user_agent else {
        return "An unknown browser".to_owned();
    };
    let browser = [
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]
    .iter()
    .find(|(mark, _)| ua.contains(mark))
    .map_or("A browser", |(_, name)| name);
    let system = [
        ("Android", "Android"),
        ("iPhone", "iOS"),
        ("iPad", "iPadOS"),
        ("Mac OS X", "macOS"),
        ("Windows", "Windows"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]
    .iter()
    .find(|(mark, _)| ua.contains(mark))
    .map(|(_, name)| *name);
    match system {
        Some(system) => format!("{browser} on {system}"),
        None => browser.to_owned(),
    }
}

/// Display only known product names, numeric versions and recognized platforms.
#[must_use]
pub fn cli_name(user_agent: Option<&str>) -> Option<String> {
    let (client, rest) = user_agent?.split_once('/')?;
    let numbered = |version: &str| {
        version.len() <= 16
            && version
                .split('.')
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    if client != "telmoni-cli" {
        let language = match client {
            "telmoni-python" => "Python",
            "telmoni-typescript" => "TypeScript",
            "telmoni-go" => "Go",
            "telmoni-rust" => "Rust",
            _ => return None,
        };
        return numbered(rest).then(|| format!("Telmoni {language} SDK {rest}"));
    }
    let (version, rest) = rest.split_once(" (")?;
    let (os, arch) = rest.strip_suffix(')')?.split_once("; ")?;
    (numbered(version) && CLI_SYSTEMS.contains(&os) && CLI_ARCHITECTURES.contains(&arch))
        .then(|| format!("Telmoni CLI {version} on {os} ({arch})"))
}

/// When an invitation runs out, in words, from its hours left counted up:
/// days to the nearest one.
#[must_use]
pub fn expires_in(hours: i64) -> String {
    match hours {
        h if h >= 48 => format!("expires in {} days", (h + 12) / 24),
        h if h >= 2 => format!("expires in {h} hours"),
        _ => "expires within the hour".to_owned(),
    }
}

pub use telmoni_types::name::isolate;

/// What leaving the workspace `name` asks first.
#[must_use]
pub fn leave_question(name: &str) -> String {
    format!(
        "Leave {}? You'll need a new invitation to come back.",
        isolate(name)
    )
}

/// The `maxlength` of a field the server caps at `chars` characters. The
/// browser counts UTF-16 units, and a character is at most two: so the
/// browser never blocks text the server takes, and the server decides.
#[must_use]
pub fn maxlength(chars: usize) -> String {
    (2 * chars).to_string()
}

/// A name field's `maxlength` (`name::MAX_LEN`).
#[must_use]
pub fn name_maxlength() -> String {
    maxlength(telmoni_types::name::MAX_LEN)
}

#[cfg(test)]
mod tests {
    use super::{ago, cli_name, expires_in};

    /// Under a minute is said so; after, whole minutes, hours, then days.
    #[test]
    fn how_long_ago_is_said_in_whole_units() {
        for (seconds, words) in [
            (0, "less than a minute ago"),
            (59, "less than a minute ago"),
            (60, "a minute ago"),
            (540, "9 minutes ago"),
            (3_600, "an hour ago"),
            (18_000, "5 hours ago"),
            (86_400, "a day ago"),
            (864_000, "10 days ago"),
        ] {
            assert_eq!(ago(seconds), words, "{seconds}");
        }
    }

    /// The CLI's own User-Agent reads in words; anything else, however close, is none.
    #[test]
    fn only_the_clis_own_user_agent_is_named() {
        for (agent, words) in [
            ("telmoni-rust/1.2", "Telmoni Rust SDK 1.2"),
            ("telmoni-typescript/1.2", "Telmoni TypeScript SDK 1.2"),
            ("telmoni-go/1.2", "Telmoni Go SDK 1.2"),
            (
                "telmoni-cli/0.3.0 (linux; x86_64)",
                "Telmoni CLI 0.3.0 on linux (x86_64)",
            ),
            (
                "telmoni-cli/1.12.0 (macos; aarch64)",
                "Telmoni CLI 1.12.0 on macos (aarch64)",
            ),
            (
                "telmoni-cli/0.2.0 (windows; x86)",
                "Telmoni CLI 0.2.0 on windows (x86)",
            ),
        ] {
            assert_eq!(cli_name(Some(agent)).as_deref(), Some(words), "{agent}");
        }
        for agent in [
            "",
            "Mozilla/5.0 (X11; Linux x86_64)",
            "telmoni-cli/0.3.0",
            "telmoni-cli/0.3.0 (linux; x86_64) approved by IT",
            "telmoni-cli/0.3.0 (linux; x86_64; signed)",
            "telmoni-cli/0.3.0 (Linux; x86_64)",
            "telmoni-cli/0.3.0 (your admin; x86_64)",
            "telmoni-cli/1.0.0 (yourlaptop; safe_to_approve)",
            "telmoni-cli/1.0.0 (linux; safe_to_approve)",
            "telmoni-cli/1.0.0 (yourlaptop; x86_64)",
            "telmoni-cli/0.3.0-rc.1 (linux; x86_64)",
            "telmoni-cli/0..3 (linux; x86_64)",
            "telmoni-cli/.3 (linux; x86_64)",
            "telmoni-cli/0.3.0  (linux; x86_64)",
            "telmoni-cli/0.3.0 (linux;x86_64)",
            "telmoni-cli/0.3.0 (linux; x86-64)",
            "telmoni-cli/0.3.0 (linuxlinuxlinuxlinux; x86_64)",
            "telmoni-cli/11111111111111111 (linux; x86_64)",
            "Telmoni-CLI/0.3.0 (linux; x86_64)",
            " telmoni-cli/0.3.0 (linux; x86_64)",
        ] {
            assert_eq!(cli_name(Some(agent)), None, "{agent:?}");
        }
        assert_eq!(cli_name(None), None);
    }

    /// A new week-long invitation reads as a week; an hour and a half as two hours.
    #[test]
    fn an_expiry_reads_as_people_count() {
        for (hours, words) in [
            (168, "expires in 7 days"),
            (150, "expires in 6 days"),
            (48, "expires in 2 days"),
            (47, "expires in 47 hours"),
            (2, "expires in 2 hours"),
            (1, "expires within the hour"),
        ] {
            assert_eq!(expires_in(hours), words, "{hours}");
        }
    }
}
