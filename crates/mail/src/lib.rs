//! Shared invitation and deletion-code content, sent through an installed
//! transport or SMTP.

use std::{fmt, sync::Arc, time::Duration};

use async_trait::async_trait;

use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
};

/// How long one SMTP send may take, start to finish: the invite form waits
/// on it, and lettre bounds only the connect.
const SEND_DEADLINE: Duration = Duration::from_secs(10);
/// Each address's connect, well under the deadline so that a dead first
/// address leaves time for the next.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const TIMED_OUT: MailError = MailError::Uncertain {
    reason: "the mail server timed out",
};
/// `MAIL_FROM` when unset.
const DEFAULT_SENDER: &str = "Telmoni <noreply@localhost>";

/// Sends mail. Cheap to clone.
#[derive(Clone)]
pub struct Mailer {
    sender: Arc<dyn MailSender>,
}

/// A transport owns its sender address; callers supply only the message.
pub struct Mail {
    /// A bare address, as auth stored it: never a display name.
    pub to: String,
    pub subject: String,
    pub text: String,
}

#[async_trait]
pub trait MailSender: Send + Sync {
    async fn send(&self, mail: &Mail) -> Result<(), MailError>;
}

/// Why a mail failed. Transports must use fixed reasons without private data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailError {
    /// This mail did not go; the next may.
    Refused {
        reason: &'static str,
        code: Option<u16>,
    },
    /// Delivery could not be confirmed; the mail may or may not have gone.
    Uncertain { reason: &'static str },
    /// No mail will go until the transport's settings are fixed.
    Misconfigured {
        reason: &'static str,
        code: Option<u16>,
    },
}

impl MailError {
    /// The status the provider or mail server answered with, if one did.
    #[must_use]
    pub const fn code(&self) -> Option<u16> {
        match *self {
            Self::Refused { code, .. } | Self::Misconfigured { code, .. } => code,
            Self::Uncertain { .. } => None,
        }
    }
}

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Refused { reason, .. }
        | Self::Uncertain { reason }
        | Self::Misconfigured { reason, .. }) = *self;
        match self.code() {
            Some(code) => write!(f, "{reason} ({code})"),
            None => f.write_str(reason),
        }
    }
}

impl std::error::Error for MailError {}

struct SmtpSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    deadline: Duration,
}

/// What an invitation says.
pub struct Invitation<'a> {
    pub to: &'a str,
    pub workspace: &'a str,
    pub invited_by: &'a str,
    pub role: telmoni_types::Role,
    pub link: &'a str,
    /// How long the link works.
    pub valid_hours: i64,
}

/// What a code to confirm deleting an account says.
pub struct DeletionCode<'a> {
    pub to: &'a str,
    pub code: &'a str,
    /// How long the code works.
    pub valid_minutes: i64,
}

impl Mailer {
    pub fn new(sender: Arc<dyn MailSender>) -> Self {
        Self { sender }
    }

    /// Every transport sends the same invitation content.
    pub async fn send_invitation(&self, invitation: &Invitation<'_>) -> Result<(), MailError> {
        self.sender.send(&invitation_mail(invitation)).await
    }

    /// Every transport sends the same deletion code content.
    pub async fn send_deletion_code(&self, code: &DeletionCode<'_>) -> Result<(), MailError> {
        self.sender.send(&deletion_code_mail(code)).await
    }
}

/// The core's SMTP transport. The getter supplies trimmed, nonblank settings
/// and errors safe to display. An absent `SMTP_URL` disables mail.
///
/// `SMTP_URL` is `smtp://host:587?tls=required` or `smtps://user:pass@host`;
/// `MAIL_FROM` defaults to `Telmoni <noreply@localhost>`.
///
/// # Errors
/// A setting refused, named without its value.
pub fn smtp(
    setting: impl Fn(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<Option<Arc<dyn MailSender>>> {
    let Some(url) = setting("SMTP_URL")? else {
        return Ok(None);
    };
    validate_smtp_url(&url)?;
    let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(&url)
        .map_err(|_| anyhow::anyhow!("SMTP_URL: invalid SMTP configuration"))?
        .timeout(Some(CONNECT_TIMEOUT))
        .build();
    let from = parse_sender(setting("MAIL_FROM")?.as_deref().unwrap_or(DEFAULT_SENDER))?;
    Ok(Some(Arc::new(SmtpSender {
        transport,
        from,
        deadline: SEND_DEADLINE,
    })))
}

/// How long something lasts, as a sentence words it: "a week", "3 days",
/// "an hour".
#[must_use]
pub fn lasting(hours: i64) -> String {
    match hours {
        168 => "a week".to_owned(),
        24 => "a day".to_owned(),
        1 => "an hour".to_owned(),
        hours if hours % 24 == 0 => format!("{} days", hours / 24),
        hours => format!("{hours} hours"),
    }
}

/// `MAIL_FROM`, a mailbox such as `Telmoni <noreply@example.com>`, checked
/// the one way every transport needs. The error never repeats the value.
pub fn parse_sender(value: &str) -> anyhow::Result<Mailbox> {
    value
        .trim()
        .parse()
        .map_err(|e| anyhow::anyhow!("MAIL_FROM: {e}"))
}

fn invitation_mail(invitation: &Invitation<'_>) -> Mail {
    let text = format!(
        "{by} invited you to join {workspace} on Telmoni, as {role}.\n\n\
         Open this link to accept (it works once, for {lasting}):\n{link}\n\n\
         If you weren't expecting this, you can ignore it.\n",
        by = invitation.invited_by,
        workspace = invitation.workspace,
        role = invitation.role,
        lasting = lasting(invitation.valid_hours),
        link = invitation.link,
    );
    Mail {
        to: invitation.to.to_owned(),
        subject: format!("Join {} on Telmoni", invitation.workspace),
        text,
    }
}

fn deletion_code_mail(code: &DeletionCode<'_>) -> Mail {
    let text = format!(
        "Your code to delete your Telmoni account is {code}.\n\n\
         It works for {minutes} minutes. Deleting your account cannot be undone.\n\n\
         If you didn't ask to delete your account, don't share this code, and \
         sign out of all devices on the Privacy page of your settings.\n",
        code = code.code,
        minutes = code.valid_minutes,
    );
    Mail {
        to: code.to.to_owned(),
        subject: format!("{} is your code to delete your Telmoni account", code.code),
        text,
    }
}

fn validate_smtp_url(raw: &str) -> anyhow::Result<()> {
    let url = url::Url::parse(raw).map_err(|_| anyhow::anyhow!("SMTP_URL: invalid URL"))?;
    let host = url
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("SMTP_URL: a host is required"))?;
    // lettre resolves the bracketed text as a name, which never answers.
    anyhow::ensure!(
        !matches!(url.host(), Some(url::Host::Ipv6(_))),
        "SMTP_URL: give a host name or an IPv4 address; an IPv6 address cannot be reached"
    );
    let loopback = telmoni_types::is_loopback_host(host);
    let tls: Vec<_> = url.query_pairs().filter(|(key, _)| key == "tls").collect();
    anyhow::ensure!(
        tls.len() <= 1,
        "SMTP_URL: tls must be specified at most once"
    );
    let encrypted = url.scheme() == "smtps"
        || (url.scheme() == "smtp" && tls.first().is_some_and(|(_, value)| value == "required"));
    anyhow::ensure!(
        loopback || encrypted,
        "SMTP_URL: remote mail requires smtps:// or smtp:// with tls=required"
    );
    // Without a password, lettre silently sends anonymously even with a username.
    anyhow::ensure!(
        url.username().is_empty() || url.password().is_some(),
        "SMTP_URL: a username requires a password"
    );
    Ok(())
}

#[async_trait]
impl MailSender for SmtpSender {
    async fn send(&self, mail: &Mail) -> Result<(), MailError> {
        let refused = |reason| MailError::Refused { reason, code: None };
        // Bare, as auth counted it: a display name could make one inbox many.
        let to: Address = mail
            .to
            .parse()
            .map_err(|_| refused("the recipient address is invalid"))?;
        let message = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(None, to))
            .subject(&mail.subject)
            .header(ContentType::TEXT_PLAIN)
            .body(mail.text.clone())
            .map_err(|_| refused("the mail could not be composed"))?;
        // No pool, so dropping a send midway leaves nothing behind.
        match tokio::time::timeout(self.deadline, self.transport.send(message)).await {
            Ok(sent) => sent.map(|_| ()).map_err(|e| failure(&e)),
            Err(_) => Err(TIMED_OUT),
        }
    }
}

/// What went wrong, safe to log: the server's reply code, never its text,
/// which can quote the recipient's address. lettre can't tell a connection
/// lost mid-dialogue from one before it, so only one never made is refused.
fn failure(e: &lettre::transport::smtp::Error) -> MailError {
    use std::io::ErrorKind::{
        AddrNotAvailable, ConnectionRefused, HostUnreachable, NetworkUnreachable,
    };
    if let Some(code) = e.status() {
        let code = u16::from(code);
        // RFC 4954's answers to a login this server can't use.
        if matches!(code, 530 | 534 | 535 | 538) {
            MailError::Misconfigured {
                reason: "the mail server refused this server's login",
                code: Some(code),
            }
        } else {
            MailError::Refused {
                reason: "the mail server refused it",
                code: Some(code),
            }
        }
    } else if e.is_timeout() {
        TIMED_OUT
    } else if e.is_client() {
        MailError::Misconfigured {
            reason: "the mail server lacks something this mail needs, such as STARTTLS, a login method, SMTPUTF8 or 8BITMIME",
            code: None,
        }
    } else if e.is_response() {
        MailError::Uncertain {
            reason: "the mail server's reply could not be read",
        }
    } else if e.is_tls() || tls_failure(e) {
        MailError::Misconfigured {
            reason: "the TLS handshake with the mail server failed",
            code: None,
        }
    } else if matches!(
        io_error(e),
        Some(ConnectionRefused | HostUnreachable | NetworkUnreachable | AddrNotAvailable)
    ) {
        MailError::Refused {
            reason: "the mail server could not be reached",
            code: None,
        }
    } else {
        MailError::Uncertain {
            reason: "the connection to the mail server was lost",
        }
    }
}

/// Whether rustls ended the connection: a refused certificate, no shared
/// protocol, or TLS to a plain port. An unreadable reply carries no rustls error.
fn tls_failure(e: &(dyn std::error::Error + 'static)) -> bool {
    std::iter::successors(Some(e), |err| err.source()).any(|err| {
        err.is::<rustls::Error>()
            || err
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref)
                .is_some_and(|inner| inner.is::<rustls::Error>())
    })
}

/// The kind of the I/O error underneath, if one is.
fn io_error(e: &(dyn std::error::Error + 'static)) -> Option<std::io::ErrorKind> {
    std::iter::successors(e.source(), |e| e.source())
        .find_map(|e| e.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_sender(listener: &tokio::net::TcpListener, deadline: Duration) -> SmtpSender {
        SmtpSender {
            transport: AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("127.0.0.1")
                .port(listener.local_addr().unwrap().port())
                .timeout(Some(Duration::from_secs(2)))
                .build(),
            from: parse_sender("sender@example.com").unwrap(),
            deadline,
        }
    }

    fn mail() -> Mail {
        Mail {
            to: "recipient@example.com".into(),
            subject: "invitation".into(),
            text: "content".into(),
        }
    }

    /// A silent server leaves delivery uncertain when the deadline expires.
    #[tokio::test]
    async fn a_silent_server_is_given_up_on_at_the_deadline() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sender = local_sender(&listener, Duration::from_millis(300));
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
            drop(socket);
        });
        let started = std::time::Instant::now();
        let result = sender.send(&mail()).await;
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(
            result,
            Err(MailError::Uncertain {
                reason: "the mail server timed out"
            })
        );
        server.abort();
    }

    /// An unreadable acceptance cannot establish that delivery failed.
    #[tokio::test]
    async fn an_unreadable_reply_after_data_is_uncertain() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sender = local_sender(&listener, SEND_DEADLINE);
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            socket.write_all(b"220 local ESMTP\r\n").await.unwrap();
            let mut data = false;
            let mut body = String::new();
            loop {
                let mut line = String::new();
                assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                if data {
                    if line == ".\r\n" {
                        assert!(body.contains("private content"));
                        socket.write_all(b"250 \xff\r\n").await.unwrap();
                        break;
                    }
                    body.push_str(&line);
                } else if line.starts_with("DATA") {
                    data = true;
                    socket.write_all(b"354 proceed\r\n").await.unwrap();
                } else {
                    socket.write_all(b"250 local\r\n").await.unwrap();
                }
            }
        });
        let result = sender
            .send(&Mail {
                to: "recipient@example.com".into(),
                subject: "invitation".into(),
                text: "private content".into(),
            })
            .await;
        server.await.unwrap();
        assert!(matches!(result, Err(MailError::Uncertain { .. })));
    }

    /// TLS spoken to a plain port is a setting to fix, not a mail that may have gone.
    #[tokio::test]
    async fn tls_to_a_plain_port_is_misconfigured() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "smtps://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        );
        let sender = SmtpSender {
            transport: AsyncSmtpTransport::<Tokio1Executor>::from_url(&url)
                .unwrap()
                .timeout(Some(Duration::from_secs(2)))
                .build(),
            from: parse_sender("sender@example.com").unwrap(),
            deadline: SEND_DEADLINE,
        };
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(b"220 local ESMTP\r\n").await.unwrap();
            let _ = socket.read_to_end(&mut Vec::new()).await;
        });
        let result = sender.send(&mail()).await;
        server.await.unwrap();
        assert_eq!(
            result,
            Err(MailError::Misconfigured {
                reason: "the TLS handshake with the mail server failed",
                code: None,
            })
        );
    }

    /// Refuse remote plaintext, ambiguous TLS and IPv6 literals without disclosing the URL.
    #[test]
    fn remote_mail_cannot_fall_back_to_plaintext() {
        for url in [
            "smtp://127.0.0.1:1025",
            "smtp://localhost:1025",
            "smtp://LOCALHOST:1025",
            "smtps://mail.example.test",
            "smtps://user:synthetic@mail.example.test",
            "smtp://user:synthetic@mail.example.test?tls=required",
        ] {
            assert!(validate_smtp_url(url).is_ok(), "{url}");
        }
        for url in [
            "smtp://user:synthetic@mail.example.test",
            "smtp://mail.example.test?tls=opportunistic",
            "smtp://mail.example.test?tls=opportunistic&tls=required",
            "smtp://localhost.evil.test",
            "smtp://127.0.0.1@evil.test",
            "smtp://127.0.0.1:synthetic@evil.test",
            "smtp://192.168.1.2",
            "smtp://[::1]:1025",
            "smtps://synthetic@[2001:db8::1]",
            "smtps://user:synthetic@[2001:db8::1]",
        ] {
            let error = validate_smtp_url(url).unwrap_err().to_string();
            assert!(error.starts_with("SMTP_URL: "), "{error}");
            assert!(!error.contains("synthetic"), "{error}");
        }
    }

    /// SMTP is optional, the sender has a default, and refusals keep setting values private.
    #[test]
    fn smtp_reads_its_two_settings() {
        let read = |settings: &'static [(&'static str, &'static str)]| {
            smtp(move |name| {
                Ok(settings
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned()))
            })
        };
        assert!(read(&[]).unwrap().is_none());
        assert!(read(&[("MAIL_FROM", "secret-sender")]).unwrap().is_none());
        assert!(
            read(&[("SMTP_URL", "smtp://127.0.0.1:1025")])
                .unwrap()
                .is_some()
        );
        assert!(parse_sender(DEFAULT_SENDER).is_ok());
        let refused = |settings, setting: &str| {
            let error = read(settings).err().unwrap().to_string();
            assert!(error.starts_with(setting), "{error}");
            assert!(!error.contains("secret"), "{error}");
        };
        refused(&[("SMTP_URL", "smtp://secret.example.test")], "SMTP_URL: ");
        refused(
            &[("SMTP_URL", "smtps://secret@mail.example.test")],
            "SMTP_URL: a username requires a password",
        );
        refused(
            &[
                ("SMTP_URL", "smtp://127.0.0.1:1025"),
                ("MAIL_FROM", "secret-sender"),
            ],
            "MAIL_FROM: ",
        );
        let unreadable = smtp(|name| anyhow::bail!("{name} must contain text"));
        assert_eq!(
            unreadable.err().unwrap().to_string(),
            "SMTP_URL must contain text"
        );
    }

    /// A lifetime in the words a sentence uses.
    #[test]
    fn lifetimes_are_worded() {
        for (hours, words) in [
            (168, "a week"),
            (24, "a day"),
            (72, "3 days"),
            (1, "an hour"),
            (12, "12 hours"),
        ] {
            assert_eq!(lasting(hours), words);
        }
    }

    /// Every transport sends these words; a change to them is made here.
    #[test]
    fn an_invitation_says_who_invites_whom_to_what_and_for_how_long() {
        let mail = invitation_mail(&Invitation {
            to: "recipient@example.com",
            workspace: "Example",
            invited_by: "Owner",
            role: telmoni_types::Role::Member,
            link: "https://example.com/invite/test-token",
            valid_hours: 7 * 24,
        });
        assert_eq!(mail.to, "recipient@example.com");
        assert_eq!(mail.subject, "Join Example on Telmoni");
        assert_eq!(
            mail.text,
            "Owner invited you to join Example on Telmoni, as member.\n\nOpen this link to accept (it works once, for a week):\nhttps://example.com/invite/test-token\n\nIf you weren't expecting this, you can ignore it.\n"
        );
    }

    /// Every transport sends these words; a change to them is made here.
    #[test]
    fn a_deletion_code_says_what_it_deletes_and_for_how_long() {
        let mail = deletion_code_mail(&DeletionCode {
            to: "owner@example.com",
            code: "123456",
            valid_minutes: 15,
        });
        assert_eq!(mail.to, "owner@example.com");
        assert_eq!(
            mail.subject,
            "123456 is your code to delete your Telmoni account"
        );
        assert_eq!(
            mail.text,
            "Your code to delete your Telmoni account is 123456.\n\nIt works for 15 minutes. Deleting your account cannot be undone.\n\nIf you didn't ask to delete your account, don't share this code, and sign out of all devices on the Privacy page of your settings.\n"
        );
    }

    /// `MAIL_FROM` is a mailbox, trimmed, and refused without its value.
    #[test]
    fn a_sender_is_a_mailbox_and_its_refusal_never_repeats_it() {
        for from in [
            "Telmoni <noreply@example.com>",
            " noreply@example.com ",
            "Telmoni <noreply@localhost>",
        ] {
            assert!(parse_sender(from).is_ok(), "{from}");
        }
        for from in [
            "",
            "secret-sender",
            "secret-sender@",
            "Telmoni <secret-sender>",
        ] {
            let error = parse_sender(from).unwrap_err().to_string();
            assert!(error.starts_with("MAIL_FROM: "), "{error}");
            assert!(!error.contains("secret"), "{error}");
        }
    }

    /// An international sender needs 8BITMIME for its header even with an ASCII body.
    #[tokio::test]
    async fn a_missing_header_capability_is_a_configuration_error() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut sender = local_sender(&listener, SEND_DEADLINE);
        sender.from = parse_sender("é@example.test").unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            socket.write_all(b"220 local ESMTP\r\n").await.unwrap();
            let mut ehlo = String::new();
            socket.read_line(&mut ehlo).await.unwrap();
            assert!(ehlo.starts_with("EHLO "));
            socket
                .write_all(b"250-local\r\n250 SMTPUTF8\r\n")
                .await
                .unwrap();
        });
        let result = sender.send(&mail()).await;
        server.await.unwrap();
        assert!(
            matches!(result, Err(MailError::Misconfigured { reason, code: None }) if reason.contains("8BITMIME"))
        );
    }

    /// A failure reads as its fixed reason and the server's code, nothing more.
    #[test]
    fn a_mail_error_shows_only_its_reason_and_code() {
        let refused = MailError::Refused {
            reason: "the mail server refused it",
            code: Some(550),
        };
        assert_eq!(refused.to_string(), "the mail server refused it (550)");
        assert_eq!(refused.code(), Some(550));
        let uncertain = MailError::Uncertain {
            reason: "the mail server timed out",
        };
        assert_eq!(uncertain.to_string(), "the mail server timed out");
        assert_eq!(uncertain.code(), None);
    }
}
