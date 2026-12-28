//! YAML decoding shared by ordinary loading and `sakusen validate`.

use serde::de::DeserializeOwned;

/// A decoder failure. The text is serde-saphyr's single-line message;
/// validation adds only the `parse yaml: ` prefix.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct YamlError(String);

fn options() -> serde_saphyr::Options {
    let mut options = serde_saphyr::Options::default();
    options.with_snippet = false;
    options
}

/// Decodes the first YAML document of `text`, or `None` when the text holds
/// no document (empty, or only comments and whitespace).
///
/// Only the first document is used, but a syntax or type error in a later
/// document still fails the decode, so a second `---` document is never
/// silently ignored.
pub fn decode_first<T: DeserializeOwned>(text: &str) -> Result<Option<T>, YamlError> {
    Ok(decode_all(text)?.into_iter().next())
}

/// Decodes every YAML document of `text`.
pub(crate) fn decode_all<T: DeserializeOwned>(text: &str) -> Result<Vec<T>, YamlError> {
    serde_saphyr::from_str_multiple_with_options(text, options()).map_err(|e| YamlError(e.to_string()))
}

/// Decodes every YAML document of `text`, forwarding a repeated mapping key to the visitor instead
/// of failing, so a strict check can report it at its line.
pub(crate) fn decode_all_repeated_keys<T: DeserializeOwned>(text: &str) -> Result<Vec<T>, YamlError> {
    let mut options = options();
    options.duplicate_keys = serde_saphyr::DuplicateKeyPolicy::PassThrough;
    serde_saphyr::from_str_multiple_with_options(text, options).map_err(|e| YamlError(e.to_string()))
}
