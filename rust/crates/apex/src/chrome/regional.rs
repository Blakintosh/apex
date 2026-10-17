//! The regional-format warning (AP-SHELL-40): many Black Ops III mod tools misread numbers when Windows' decimal
//! symbol is a comma.

/// Set to a symbol, Apex takes it for Windows' decimal symbol (tests and Chase never depend on the machine's region).
pub const SYMBOL_VARIABLE: &str = "APEX_DECIMAL_SYMBOL";

/// The banner's text and its button.
pub const BANNER: &str = "Windows is set to use a comma as the decimal symbol. Many Black Ops III mod tools misread numbers that way.";

/// The banner's tooltip (0.4.4's `DecimalCommaDetail`).
pub const DETAIL: &str = "Set the decimal symbol to a full stop (.) in Region > Additional settings, then restart the mod tools. Apex reads and writes numbers the same either way, but the game's tools do not, and values can come out wrong in assets and builds.";

/// The banner for `symbol` (text, tooltip), when it is a comma.
pub fn warning(symbol: Option<&str>) -> Option<(&'static str, &'static str)> {
    symbol.filter(|s| is_comma(s)).map(|_| (BANNER, DETAIL))
}

/// Windows' decimal symbol now: the override, else the user's regional format.
pub fn decimal_symbol() -> Option<String> {
    symbol_or(std::env::var(SYMBOL_VARIABLE).ok(), winx::locale::decimal_symbol)
}

/// The override when it names a symbol, else what `system` reports.
fn symbol_or(var: Option<String>, system: impl FnOnce() -> Option<String>) -> Option<String> {
    var.filter(|s| !s.is_empty()).or_else(system)
}

/// Whether `symbol` is the comma that trips the tools.
pub fn is_comma(symbol: &str) -> bool {
    symbol.trim() == ","
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prop_32_the_override_symbol_raises_the_banner_once() {
        // APEX_DECIMAL_SYMBOL=, stands for Windows' decimal symbol, whatever the machine's region is.
        let symbol = symbol_or(Some(",".into()), || Some(".".into()));
        let (text, detail) = warning(symbol.as_deref()).expect("a comma raises the banner");
        let mut alerts = crate::persist::Alerts::default();
        // The first frame runs once, and a second start-up check stacks on the same banner.
        for _ in 0..2 {
            alerts.push(text.into(), detail.into(), true, Some(crate::persist::AlertAction::OpenRegionSettings));
        }
        assert_eq!(alerts.items.len(), 1);
        // Unset or empty, the machine's own symbol decides.
        assert_eq!(symbol_or(Some(String::new()), || Some(".".into())).as_deref(), Some("."));
        assert_eq!(warning(symbol_or(None, || Some(".".into())).as_deref()), None);
    }

    #[test]
    fn ap_shell_40_only_a_comma_warns() {
        assert!(is_comma(","));
        assert!(!is_comma("."));
        assert!(!is_comma(""));
    }

    #[test]
    fn ap_shell_40_the_banner_carries_its_detail_and_stacks_once() {
        assert_eq!(warning(Some(".")), None);
        assert_eq!(warning(None), None);
        let (text, detail) = warning(Some(",")).expect("a comma warns");
        assert!(text.starts_with("Windows is set to use a comma"));
        assert!(detail.starts_with("Set the decimal symbol to a full stop (.) in Region > Additional settings"));
        let mut alerts = crate::persist::Alerts::default();
        for _ in 0..2 {
            alerts.push(text.into(), detail.into(), true, Some(crate::persist::AlertAction::OpenRegionSettings));
        }
        assert_eq!(alerts.items.len(), 1);
        assert_eq!(alerts.items[0].detail, detail);
        assert!(alerts.items[0].error);
    }
}
