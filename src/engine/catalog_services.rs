//! What each declared-service check looks for, one entry per service.

/// An env-name prefix and the fields it usually configures. A name counts
/// when it has the prefix or is one of the fields (DISCORD_BOT_TOKEN
/// counts for DISCORD_ without being listed).
pub struct EnvPrefix {
    pub prefix: &'static str,
    pub names: &'static [&'static str],
}

/// The homepage half of a check: patterns matched against the lowercased
/// live page, and what to report either way.
pub struct Live {
    pub patterns: &'static [&'static str],
    pub found: &'static str,
    /// Reported when the code shows the service but the fetched page does
    /// not.
    pub missing: &'static str,
    pub missing_suggestions: &'static [&'static str],
}

pub struct ServiceEntry {
    pub id: &'static str,
    pub title: &'static str,
    /// The check's own env prefixes, asked first.
    pub env: &'static [EnvPrefix],
    pub live: Option<Live>,
    /// Source patterns: the check's own, then the ones `launchkit init`
    /// declares the service from.
    pub code: &'static [&'static str],
    /// Dependency names, matched case-insensitively as substrings of a
    /// manifest's dependency list only.
    pub deps: &'static [&'static str],
    /// Env prefixes `launchkit init` declares the service from, asked last.
    pub signal_env: &'static [EnvPrefix],
    pub code_found: &'static str,
    pub not_found: &'static str,
    pub not_found_suggestions: &'static [&'static str],
}

// The 34.2 generator replaces this table with every service.
pub const SERVICES: &[ServiceEntry] = &[ServiceEntry {
    id: "paypal",
    title: "PayPal",
    env: &[EnvPrefix {
        prefix: "PAYPAL_",
        names: &["PAYPAL_CLIENT_ID", "PAYPAL_CLIENT_SECRET"],
    }],
    live: None,
    code: &[
        r"paypal\.com/sdk",
        r"@paypal/",
        r"paypal-js",
        r"PayPalButtons",
        r"paypalobjects\.com",
    ],
    deps: &["paypal"],
    signal_env: &[],
    code_found: "PayPal SDK initialization found",
    not_found: "PayPal is declared but SDK not found",
    not_found_suggestions: &[
        "Add PayPal SDK script or @paypal/react-paypal-js",
        "Configure PAYPAL_CLIENT_ID in environment",
    ],
}];
