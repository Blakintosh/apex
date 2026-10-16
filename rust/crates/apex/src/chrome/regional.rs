//! The regional-format warning (AP-SHELL-40): many Black Ops III mod tools misread numbers when Windows' decimal
//! symbol is a comma.

/// Set to a symbol, Apex takes it for Windows' decimal symbol (tests and Chase never depend on the machine's region).
pub const SYMBOL_VARIABLE: &str = "APEX_DECIMAL_SYMBOL";

/// The banner's text and its button.
pub const BANNER: &str = "Windows is set to use a comma as the decimal symbol. Many Black Ops III mod tools misread numbers that way.";

/// Windows' decimal symbol now: the override, else the user's regional format.
pub fn decimal_symbol() -> Option<String> {
    std::env::var(SYMBOL_VARIABLE).ok().filter(|s| !s.is_empty()).or_else(winx::locale::decimal_symbol)
}

/// Whether `symbol` is the comma that trips the tools.
pub fn is_comma(symbol: &str) -> bool {
    symbol.trim() == ","
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_40_only_a_comma_warns() {
        assert!(is_comma(","));
        assert!(!is_comma("."));
        assert!(!is_comma(""));
    }
}
