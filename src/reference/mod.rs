pub(crate) mod define_xml;
pub(crate) mod external_dictionary;
pub(crate) mod library;
pub(crate) mod metadata;
pub(crate) mod stf;

/// Reference table names use lowercase identifiers, distinct from
/// the uppercase submitted dataset selectors.
pub(crate) fn is_reference_table_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}
