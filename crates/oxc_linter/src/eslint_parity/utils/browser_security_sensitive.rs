//! Names of secrets, and calls that send data to analytics: `utils/sensitive-value-evidence.js` and
//! `utils/analytics-sinks.js` of the plugin.

use std::borrow::Cow;

use cow_utils::CowUtils;

use oxc_ast::ast::CallExpression;

use super::{browser_security::Member, estree_nodes::identifier_name};
use crate::eslint_parity::source_code::is_whitespace;

/// `identifierWords` of `@interlace/eslint-devkit`: the lowercase words of a name in any casing.
pub fn identifier_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = name.chars().peekable();
    while let Some(char) = chars.next() {
        if matches!(char, '_' | '-' | '.' | '$') || is_whitespace(char) {
            if !current.is_empty() {
                words.push(current.cow_to_lowercase().into_owned());
                current.clear();
            }
            continue;
        }
        if let Some(previous) = current.chars().next_back() {
            let is_boundary = ((previous.is_ascii_lowercase() || previous.is_ascii_digit())
                && char.is_ascii_uppercase())
                || (previous.is_ascii_alphabetic() && char.is_ascii_digit())
                || (previous.is_ascii_digit() && char.is_ascii_alphabetic())
                // The last capital of an acronym starts the next word
                || (previous.is_ascii_uppercase()
                    && char.is_ascii_uppercase()
                    && chars.peek().is_some_and(char::is_ascii_lowercase));
            if is_boundary {
                words.push(current.cow_to_lowercase().into_owned());
                current.clear();
            }
        }
        current.push(char);
    }
    if !current.is_empty() {
        words.push(current.cow_to_lowercase().into_owned());
    }
    words
}

/// `nameHasAnyWord` of `@interlace/eslint-devkit`: whether a term is a run of whole words.
pub fn name_has_any_word<T: AsRef<str>>(name: &str, terms: &[T]) -> bool {
    let words = identifier_words(name);
    terms.iter().any(|term| {
        let needle = identifier_words(term.as_ref());
        !needle.is_empty() && words.windows(needle.len()).any(|window| window == needle)
    })
}

/// Words that name a credential whose holder can act as the user.
pub const BEARER_CREDENTIAL_TERMS: [&str; 9] = [
    "jwt",
    "token",
    "bearer",
    "auth",
    "authorization",
    "session",
    "sid",
    "credential",
    "credentials",
];

/// Words that name a secret that is not a bearer credential.
pub const NON_BEARER_SECRET_TERMS: [&str; 21] = [
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "secret",
    "api key",
    "apikey",
    "private key",
    "secret key",
    "encryption key",
    "signing key",
    "client secret",
    "credit card",
    "card number",
    "cvv",
    "cvc",
    "ssn",
    "social security",
    "seed phrase",
    "mnemonic",
    "recovery code",
];

/// Words that say a value measures something, such as `tokenCount`.
const MEASUREMENT_TERMS: [&str; 15] = [
    "count",
    "length",
    "size",
    "limit",
    "total",
    "index",
    "offset",
    "expiry",
    "expires",
    "expiration",
    "ttl",
    "timeout",
    "version",
    "enabled",
    "visible",
];

/// The words of a storage key in the singular, so `tokens` matches `token`.
fn singular_words(key: &str) -> String {
    let mut normalized = String::with_capacity(key.len());
    for char in key.chars() {
        if !matches!(char, '/' | '?' | '&' | '=' | ':' | '#' | '%' | '+' | '*') {
            normalized.push(char);
        } else if !normalized.ends_with('-') {
            normalized.push('-');
        }
    }
    let words: Vec<String> = identifier_words(&normalized)
        .into_iter()
        .map(|mut word| {
            if word.encode_utf16().count() > 3 && word.ends_with('s') && !word.ends_with("ss") {
                word.pop();
            }
            word
        })
        .collect();
    words.join(" ")
}

/// Whether the key names a measure of something, such as a count, and not the thing itself.
pub fn names_measurement_only(key: &str) -> bool {
    name_has_any_word(&singular_words(key), &MEASUREMENT_TERMS)
}

/// Whether the key names one of `terms` and not only a measure of it.
///
/// Serves both `namesBearerCredential` and `namesNonBearerSecret`, which differ in the terms.
pub fn names_secret<T: AsRef<str>>(key: &str, terms: &[T]) -> bool {
    !names_measurement_only(key) && name_has_any_word(&singular_words(key), terms)
}

/// `isAnalyticsTransmission` of the plugin: a call that sends data to an analytics service.
///
/// `extra_methods` count on the `analytics` client only.
pub fn is_analytics_call<T: AsRef<str>>(call: &CallExpression<'_>, extra_methods: &[T]) -> bool {
    if identifier_name(&call.callee) == Some("gtag") {
        return true;
    }
    let Some(callee) = Member::of(&call.callee) else { return false };
    let Some(method) = callee.property_name() else { return false };
    let methods_of = |client: &str| -> Option<&'static [&'static str]> {
        Some(match client {
            "analytics" => &["track", "identify", "page", "screen", "group"],
            "mixpanel" => &["track", "identify", "register"],
            "posthog" => &["capture", "identify", "setPersonProperties"],
            "amplitude" => &["track", "logEvent", "identify"],
            "Sentry" => &["setUser", "setContext"],
            "dataLayer" => &["push"],
            _ => return None,
        })
    };
    // The client is a name, or a property of the global object such as `window.posthog`
    let client = identifier_name(callee.object).map(Cow::Borrowed).or_else(|| {
        let member = Member::of(callee.object)?;
        matches!(identifier_name(member.object), Some("window" | "self" | "globalThis"))
            .then(|| member.property_name())
            .flatten()
    });
    let Some(client) = client else { return false };
    let Some(methods) = methods_of(&client) else { return false };
    methods.contains(&method.as_ref())
        || (client == "analytics" && extra_methods.iter().any(|extra| extra.as_ref() == method))
}
