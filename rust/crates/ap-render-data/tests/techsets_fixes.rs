//! Bugs in 0.4.4's techset code that the port fixes (docs/rust/parity.md, "Fixed from 0.4.4").

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]

mod techsets_support;

use std::collections::HashMap;

use ap_render_data::techsets::{MaterialType, TechsetdefLibrary, evaluate_expression, evaluate_material};
use techsets_support::scratch;

fn library(name: &str, text: &str) -> TechsetdefLibrary {
    let root = scratch(name);
    std::fs::create_dir_all(root.join("types")).unwrap();
    std::fs::write(root.join("types").join("t.techsetdef"), text).unwrap();
    TechsetdefLibrary::new(&root).unwrap()
}

/// A techsetdef ending in `Element("x") :` (a parent about to be typed, a file mid-save) made the C# parser index
/// past its last token and throw, so the material type failed to load at all. Now it is a parse warning and the
/// elements before it load.
#[test]
fn ap_rnd_fix_techsetdef_parent_at_end() {
    let lib = library("fix-parent-at-end", "float1( \"a\" ) { value = \"1\" }\nTechnique( \"lit\" ) :");
    let t = lib.load("t", MaterialType::None).unwrap();
    assert_eq!(t.elements.len(), 1);
    assert_eq!(t.warnings(), ["t.techsetdef: parse error line 3: expected '{', got ''"]);

    let lib = library("fix-call-parent-at-end", "float1( \"a\" ) { value = \"1\" }\nfloat1( \"b\" ) { value = Tweak() :");
    let t = lib.load("t", MaterialType::None).unwrap();
    assert_eq!(t.elements.len(), 1);
    assert_eq!(t.warnings(), ["t.techsetdef: parse error line 3: expected '}', got ''"]);
}

/// `sign()` of NaN (`sign( 0 / 0 )`, or a NaN from a GDT value) threw .NET's ArithmeticException, which the
/// evaluator didn't catch: the whole material failed. Now it is an expression error: that constant is 0 with a
/// warning.
#[test]
fn ap_rnd_fix_sign_of_nan() {
    assert_eq!(evaluate_expression("sign( 0 / 0 )", None).unwrap_err().0, "Expression \"sign( 0 / 0 )\": sign() of NaN");
    assert_eq!(evaluate_expression("sign( float2( -2, 0 ) )", None).unwrap(), [-1.0, 0.0]);
    let lib = library("fix-sign-nan", "float1( \"s\" ) { value = \"sign( <x> / 0 )\" }\nfloat1( \"ok\" ) { value = \"2\" }\n");
    let t = lib.load("t", MaterialType::None).unwrap();
    let m = evaluate_material(&t, &HashMap::from([("x".to_owned(), "0".to_owned())]), None);
    assert_eq!((m.constants["s"].values[0], m.constants["ok"].values[0]), (0.0, 2.0));
    assert_eq!(m.warnings, ["s: Expression \"sign( 0 / 0 )\": sign() of NaN; using 0"]);
}

/// A constant whose value (or axis) is an unquoted constructor, `value = float3( <a>, <b>, 0 )`, threw out of the
/// C# evaluator, failing every element of the material. Now that constant is 0 with a warning saying to quote it.
#[test]
fn ap_rnd_fix_constant_call_value() {
    let lib = library(
        "fix-call-value",
        "float3( \"v\" ) { value = float3( <a>, <b>, 0 ) }\nfloat2( \"w\" ) { x = Tweak( 1 ) y = \"3\" }\nfloat1( \"ok\" ) { value = \"2\" }\n",
    );
    let t = lib.load("t", MaterialType::None).unwrap();
    let m = evaluate_material(&t, &HashMap::new(), None);
    assert_eq!(m.constants["v"].values, [0.0, 0.0, 0.0]);
    assert_eq!(m.constants["w"].values, [0.0, 0.0]);
    assert_eq!(m.constants["ok"].values, [2.0]);
    assert_eq!(
        m.warnings,
        [
            "v: unsupported value float3(<a>, <b>, 0) (quote the expression); using 0",
            "w: unsupported axis value Tweak(1) (quote the expression); using 0"
        ]
    );
}
