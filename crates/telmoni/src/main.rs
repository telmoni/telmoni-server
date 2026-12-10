//! The core binary: the web app with the core's own parts (sign-in through
//! any OIDC provider, mail over SMTP, no limits).

use std::process::ExitCode;

fn main() -> ExitCode {
    telmoni_web::main(
        telmoni_log::Service {
            name: "telmoni",
            version: env!("CARGO_PKG_VERSION"),
        },
        None,
        async |settings| telmoni_server::Parts::from_env(settings).await,
    )
}

#[cfg(test)]
mod tests {
    /// The copied template parses in full and provides a sender.
    #[test]
    fn the_env_template_loads() {
        let template = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env.example");
        let settings = dotenvy::from_path_iter(template)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let mail_from = settings.iter().find(|(name, _)| name == "MAIL_FROM");
        telmoni_mail::parse_sender(&mail_from.expect("MAIL_FROM in the template").1).unwrap();
    }
}
