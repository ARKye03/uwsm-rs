//! Small helpers shared across commands.

/// Boolean'ish string to bool, as python `str2bool_plus(s)`: numbers are true when > 0,
/// empty/no/false/n are false, yes/true/y are true (case-insensitive). `None` if neither.
#[must_use]
pub fn str2bool(s: &str) -> Option<bool> {
    // shortcut: python isnumeric() also accepts non-ASCII digits; ASCII only here, extend if anyone sets such values.
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return Some(s.bytes().any(|b| b != b'0'));
    }
    match s.to_lowercase().as_str() {
        "" | "no" | "false" | "n" => Some(false),
        "yes" | "true" | "y" => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn str2bool_accepts_true_words_and_positive_numbers() {
        for s in ["yes", "TRUE", "y", "1", "42"] {
            assert_eq!(str2bool(s), Some(true), "{s}");
        }
    }

    #[test]
    fn str2bool_accepts_false_words_zero_and_empty() {
        for s in ["no", "False", "n", "0", "00", ""] {
            assert_eq!(str2bool(s), Some(false), "{s}");
        }
    }

    #[test]
    fn str2bool_rejects_other_strings() {
        assert_eq!(str2bool("maybe"), None);
    }
}
