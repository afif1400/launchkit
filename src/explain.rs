//! What a security finding means, how it can be abused and how to fix it,
//! for a reader who is new to the subject.

pub struct Explanation {
    pub what: &'static str,
    pub abuse: Vec<&'static str>,
    pub fix: &'static str,
    /// The name of its page in the OWASP Top 10:2025, such as
    /// `A07_2025-Authentication_Failures`, when it has one.
    pub owasp: Option<&'static str>,
}

/// What an attacker gains when a header is missing or weak.
const HEADERS: [(&str, &str); 4] = [
    (
        "Content-Security-Policy",
        "Content-Security-Policy: if an attacker gets a script into a page, for example through a comment, the browser runs it. The script can read what the visitor sees and types.",
    ),
    (
        "Strict-Transport-Security",
        "Strict-Transport-Security: on public Wi-Fi, an attacker can keep a visitor on plain http:// and read or change the traffic.",
    ),
    (
        "X-Content-Type-Options",
        "X-Content-Type-Options: the browser may guess that an uploaded file is a script or a web page, and run it.",
    ),
    (
        "Referrer-Policy",
        "Referrer-Policy: older browsers tell other sites the full page address, which can hold a password reset link.",
    ),
];

/// The explanation for a finding of the check `id`, or None when it is not
/// about security.
pub fn explain(id: &str, failed: bool, message: &str) -> Option<Explanation> {
    Some(match id {
        "secrets" => Explanation {
            what: "A value that looks like a real key or password is written in the project's files.",
            abuse: vec!["Anyone who can read the files can copy it: from a public repository, from a leaked backup or, for code that runs in the browser, from the page itself. They can then use the service as you, to read your data or run up your bill."],
            fix: "If the value is real, first create a new key at the provider and turn the old one off. Removing it from the code is not enough, because git history keeps it. Then read the new one from an environment variable. A Google key that the browser needs can stay, if you limit it to your site's address in Google Cloud.",
            owasp: Some("A07_2025-Authentication_Failures"),
        },
        "vulnerability" => Explanation {
            what: "A package the project uses has a known security hole.",
            abuse: vec!["The details are public, and attackers scan the internet for sites that still have the hole. What they can do depends on the package, from slowing the site down to running their own code on the server."],
            fix: "Run the audit command below to see which packages are affected. Update them to a version without the hole, then run your tests. If there is no such version, replace the package or check that your code does not use the affected part.",
            owasp: Some("A03_2025-Software_Supply_Chain_Failures"),
        },
        "security_headers" => Explanation {
            what: "Security headers tell the visitor's browser to block common attacks. A missing one is not a hole by itself, but it can make another mistake much worse.",
            abuse: HEADERS
                .iter()
                .filter(|(name, _)| message.contains(name))
                .map(|(_, abuse)| *abuse)
                .collect(),
            fix: "Set the headers once, in the settings of your framework or host. A strict content policy can block your own scripts, so try it first as Content-Security-Policy-Report-Only.",
            owasp: Some("A02_2025-Security_Misconfiguration"),
        },
        // Its warnings are about the configured URL or a renewal weeks away.
        "ssl" if failed => Explanation {
            what: "HTTPS encrypts what visitors send, and the certificate proves that they reached your real site. Here the encryption is missing, or the certificate is not valid or about to end.",
            abuse: vec!["Without it, someone on the same network, such as public Wi-Fi, can read or change the traffic, including passwords. A browser warning does not solve this: visitors who click through it on your site will also click through an attacker's."],
            fix: "Use a certificate that renews by itself. Many hosts include one, and Let's Encrypt is free. Make sure it covers every name you use, such as www, and send http:// visitors to https://.",
            owasp: Some("A04_2025-Cryptographic_Failures"),
        },
        "email_auth" => Explanation {
            what: "SPF and DMARC are DNS records that tell mail providers which servers may send email for your domain. At least one of them is missing or wrong.",
            abuse: vec!["Someone can send email that looks like it comes from you, such as a fake invoice or password reset for your customers. Your own email can also land in spam."],
            fix: "Add both records where you manage the domain. Start DMARC with p=none to see who sends as you, then move to quarantine or reject: p=none only watches.",
            owasp: None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::catalog::CHECKS;

    #[test]
    fn every_security_check_is_explained() {
        let explained: Vec<_> = CHECKS
            .iter()
            .filter(|c| explain(c.id, true, "").is_some())
            .map(|c| c.category)
            .collect();
        assert_eq!(explained, ["SECURITY", "SSL", "EMAIL", "SECRETS", "DEPS"]);
        // An unreachable site or a renewal weeks away is not a hole.
        assert!(explain("ssl", false, "").is_none());
    }

    #[test]
    fn only_the_headers_at_fault_are_explained() {
        let found = |message| {
            let all = explain("security_headers", false, message).unwrap().abuse;
            all.iter()
                .map(|a| a.split(':').next().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found(
                "prod missing: Referrer-Policy (weak Content-Security-Policy: script-src allows *)"
            ),
            ["Content-Security-Policy", "Referrer-Policy"]
        );
        assert_eq!(
            found("prod missing: Strict-Transport-Security, X-Content-Type-Options (invalid or ineffective)"),
            ["Strict-Transport-Security", "X-Content-Type-Options"]
        );
    }
}
