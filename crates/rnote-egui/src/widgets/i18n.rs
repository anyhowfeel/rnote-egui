//! Single entry point for user-facing strings.
//!
//! Every translatable literal goes through [`tr`] or [`trc`], so a later i18n step only has to
//! swap these bodies for a catalog lookup and extract messages with the keywords `tr` and `trc:1c,2`.

pub fn tr(msgid: &str) -> String {
    msgid.to_owned()
}

/// Translation with a disambiguating context, like gettext's `pgettext`.
pub fn trc(_context: &str, msgid: &str) -> String {
    msgid.to_owned()
}
