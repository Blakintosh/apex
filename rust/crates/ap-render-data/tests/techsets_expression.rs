//! The techsetdef expression evaluator (AP-DATA-93): HLSL-style vectors, broadcast, swizzles, the builtin
//! functions and casts, and its errors.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]

use ap_render_data::techsets::{ExpressionScope, evaluate_expression, srgb_to_linear};

fn eval(text: &str) -> Vec<f64> {
    evaluate_expression(text, None).unwrap_or_else(|e| unreachable!("{text}: {e}"))
}

fn error(text: &str) -> String {
    evaluate_expression(text, None).unwrap_err().0
}

#[test]
fn ap_data_93_operators_precedence_and_vectors() {
    assert_eq!(eval("1 + 2 * 3 - 4 / 2"), [5.0]);
    assert_eq!(eval("-(2 + 3) * +2"), [-10.0]);
    assert_eq!(eval("7 % 3"), [1.0]);
    assert_eq!(eval("-7 % 3"), [-1.0], "% truncates like C");
    assert_eq!(eval("1 < 2 && 2 <= 2 || 0"), [1.0]);
    assert_eq!(eval("!0 == 1"), [1.0]);
    assert_eq!(eval("3 > 2 ? 10 : 20"), [10.0]);
    assert_eq!(eval("float3( 1, 0, 1 ) ? 5 : float3( 7, 8, 9 )"), [5.0, 8.0, 5.0], "?: per component");
    assert_eq!(eval("float3( 1, 2, 3 ) * 2"), [2.0, 4.0, 6.0], "a scalar broadcasts");
    assert_eq!(eval("float4( 1, 2, 3, 4 ) + float2( 10, 20 )"), [11.0, 22.0], "two vectors truncate to the shorter");
    assert_eq!(eval("float4( float2( 1, 2 ), 3, 4 ).wzyx"), [4.0, 3.0, 2.0, 1.0]);
    assert_eq!(eval("float3( 1, 2, 3 ).rg"), [1.0, 2.0]);
    assert_eq!(eval("(5).xxx"), [5.0, 5.0, 5.0], "a scalar swizzles to any width");
    assert_eq!(eval("float3( 2 )"), [2.0, 2.0, 2.0]);
    assert_eq!(eval("1.5e2 + .5 + 2.f + 3u + true + false"), [156.5]);
    assert_eq!(eval("uint( -3.7 ) + int( -3.7 ) + bool( 0.1 )"), [-2.0]);
    assert_eq!(eval("uint2( 3.9, 1e12 )"), [3.0, f64::from(u32::MAX)]);
}

#[test]
fn ap_data_93_builtins() {
    assert_eq!(eval("round( 2.5 ) + round( 3.5 )"), [6.0], "round to even");
    assert_eq!(eval("fmod( -7, 3 )"), [-1.0]);
    assert_eq!(eval("frac( -1.25 )"), [0.75]);
    assert_eq!(eval("step( 0.5, float2( 0.4, 0.6 ) )"), [0.0, 1.0]);
    assert_eq!(eval("smoothstep( 0, 1, 0.5 )"), [0.5]);
    assert_eq!(eval("clamp( float3( -1, 0.5, 2 ), 0, 1 )"), [0.0, 0.5, 1.0]);
    assert_eq!(eval("saturate( 1.5 ) + lerp( 0, 10, 0.25 ) + mad( 2, 3, 1 )"), [10.5]);
    assert_eq!(eval("dot( float3( 1, 2, 3 ), float3( 4, 5, 6 ) )"), [32.0]);
    assert_eq!(eval("cross( float3( 1, 0, 0 ), float3( 0, 1, 0 ) )"), [0.0, 0.0, 1.0]);
    assert_eq!(eval("length( float2( 3, 4 ) ) + distance( 1, 4 )"), [8.0]);
    assert_eq!(eval("normalize( float2( 3, 4 ) )"), [0.6, 0.8]);
    assert_eq!(eval("max( 1, float2( 0, 2 ) ) + min( 1, 2 )"), [2.0, 3.0]);
    assert_eq!(eval("pow( 2, 10 ) + exp2( 3 ) + log2( 8 ) + log10( 100 ) + sqrt( 16 ) + rsqrt( 4 )"), [1024.0 + 8.0 + 3.0 + 2.0 + 4.0 + 0.5]);
    assert_eq!(eval("abs( -2 ) + ceil( 1.2 ) + floor( 1.8 ) + trunc( -1.8 ) + sign( -3 ) + sign( 0 )"), [2.0 + 2.0 + 1.0 - 1.0 - 1.0]);
    assert!((eval("degrees( radians( 90 ) )")[0] - 90.0).abs() < 1e-12);
    assert_eq!(eval("all( float2( 1, 0 ) ) + any( float2( 1, 0 ) )"), [1.0]);
    assert_eq!(eval("atan2( 1, 1 ) * 4"), [std::f64::consts::PI]);
    assert!(eval("max( 0 / 0, 1 )")[0].is_nan(), "NaN wins, as .NET's Math.Max");
    let s = eval("srgb_to_linear( float3( 0.04, 0.5, 2 ) )");
    assert_eq!(s[0], 0.04 / 12.92);
    assert_eq!(s[1], ((0.5 + 0.055) / 1.055f64).powf(2.4));
    assert_eq!(s[2], 1.0, "clamped to 1");
    assert_eq!(srgb_to_linear(-1.0), 0.0);
}

#[test]
fn ap_data_93_errors_say_what_and_where() {
    assert_eq!(error("1 +"), "Expression \"1 +\": unexpected end");
    assert_eq!(error("(1"), "Expression \"(1\": expected ')'");
    assert_eq!(error("1 ? 2"), "Expression \"1 ? 2\": expected ':'");
    assert_eq!(error("nope"), "Expression \"nope\": unknown name 'nope'");
    assert_eq!(error("nope( 1 )"), "Expression \"nope( 1 )\": unknown function 'nope'");
    assert_eq!(error("float0( 1 )"), "Expression \"float0( 1 )\": unknown function 'float0'");
    assert_eq!(error("pow( 1 )"), "Expression \"pow( 1 )\": pow() takes 2 argument(s), got 1");
    assert_eq!(error("float3( 1, 2 )"), "Expression \"float3( 1, 2 )\": float3() takes 3 components, got 2");
    assert_eq!(error("float2( 1, 2 ).z"), "Expression \"float2( 1, 2 ).z\": swizzle '.z' out of range for a 2-component value");
    assert_eq!(error("float2( 1, 2 ).q"), "Expression \"float2( 1, 2 ).q\": bad swizzle '.q'");
    assert_eq!(error("1 2"), "Expression \"1 2\": unexpected '2'");
    assert_eq!(error("1.2.3"), "Expression \"1.2.3\": bad number '1.2.3'");
    assert_eq!(error("cross( 1, 2 )"), "Expression \"cross( 1, 2 )\": cross() takes two float3");
    assert_eq!(error("#"), "Expression \"#\": unexpected '#'");
}

#[test]
fn ap_data_93_names_and_texture_properties_come_from_the_scope() {
    struct Scope;
    impl ExpressionScope for Scope {
        fn resolve_name(&mut self, name: &str) -> Option<Vec<f64>> {
            (name == "tint").then(|| vec![0.5, 0.25, 1.0, 1.0])
        }
        fn resolve_texture_property(&mut self, texture: &str, property: &str) -> Option<f64> {
            (texture == "colorMap" && property == "height").then_some(128.0)
        }
    }
    let mut s = Scope;
    assert_eq!(evaluate_expression("tint.y * colorMap.height", Some(&mut s)).unwrap(), [32.0]);
    let e = evaluate_expression("colorMap.depth", Some(&mut s)).unwrap_err().0;
    assert_eq!(e, "Expression \"colorMap.depth\": unknown name 'colorMap'", "an unknown property falls back to a name");
}
