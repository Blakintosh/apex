//! The evaluator for techsetdef value expressions (C# `HlslExpression`, APE `hlsl_expr_eval`, materials.md §2.4):
//! doubles in vectors of 1 to 4 components; HLSL constructors and swizzles; `+ - * / %`, comparisons, `&& || !` and
//! `?:`; and the builtin functions, `srgb_to_linear` among them. A scalar broadcasts against a vector, and two vectors
//! truncate to the shorter.

use ap_gdf::num::{Style, parse_double};

/// The names an expression can look up.
pub trait ExpressionScope {
    /// The value of a named constant (another float1..4 element), or `None` when unknown.
    fn resolve_name(&mut self, name: &str) -> Option<Vec<f64>>;
    /// A texture property used as `<texture>.width`, `.height`, `.depth`, `.denormAdd` or `.denormMul`; `None` when
    /// unknown.
    fn resolve_texture_property(&mut self, texture: &str, property: &str) -> Option<f64>;
}

/// A syntax error, an unknown name or function: the message (`Expression "...": ...`).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ExpressionError(pub String);

type Value = Vec<f64>;
type Eval<T> = Result<T, ExpressionError>;

/// Evaluates `text`; the result has 1 to 4 components.
pub fn evaluate(text: &str, scope: Option<&mut dyn ExpressionScope>) -> Eval<Value> {
    let mut p = Parser { s: text.chars().collect(), text, i: 0, scope };
    let v = p.expression()?;
    p.skip_ws();
    if p.i < p.s.len() {
        let rest: String = p.s[p.i..].iter().collect();
        return Err(p.error(&format!("unexpected '{rest}'")));
    }
    Ok(v)
}

/// `srgb_to_linear` of one component: `c = clamp(c, 0, 1); c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)`.
pub fn srgb_to_linear(c: f64) -> f64 {
    let c = clamp(c, 0.0, 1.0);
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// .NET `Math.Max`: NaN wins, and +0 beats -0.
fn net_max(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        a
    } else if b.is_nan() {
        b
    } else if a == b {
        if a.is_sign_negative() { b } else { a }
    } else if a > b {
        a
    } else {
        b
    }
}

/// .NET `Math.Min`: NaN wins, and -0 beats +0.
fn net_min(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        a
    } else if b.is_nan() {
        b
    } else if a == b {
        if a.is_sign_negative() { a } else { b }
    } else if a < b {
        a
    } else {
        b
    }
}

/// .NET `Math.Clamp`: below the minimum is the minimum, above the maximum the maximum, anything else (NaN) itself.
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

fn map(a: &[f64], f: impl Fn(f64) -> f64) -> Value {
    a.iter().map(|&x| f(x)).collect()
}

/// A componentwise binary op with HLSL-style scalar broadcast; two vectors truncate to the shorter.
fn zip(a: &[f64], b: &[f64], f: impl Fn(f64, f64) -> f64) -> Value {
    let n = if a.len() == 1 { b.len() } else if b.len() == 1 { a.len() } else { a.len().min(b.len()) };
    (0..n).map(|k| f(a[if a.len() == 1 { 0 } else { k }], b[if b.len() == 1 { 0 } else { k }])).collect()
}

fn zip3(a: &[f64], b: &[f64], c: &[f64], f: impl Fn(f64, f64, f64) -> f64) -> Value {
    let n = [a.len(), b.len(), c.len()].into_iter().filter(|&x| x > 1).min().unwrap_or(1);
    let at = |v: &[f64], k: usize| v[if v.len() == 1 { 0 } else { k }];
    (0..n).map(|k| f(at(a, k), at(b, k), at(c, k))).collect()
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn length(a: &[f64]) -> f64 {
    dot(a, a).sqrt()
}

fn truthy(x: f64) -> bool {
    x != 0.0
}

fn bit(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

struct Parser<'a, 's> {
    s: Vec<char>,
    text: &'a str,
    i: usize,
    scope: Option<&'s mut dyn ExpressionScope>,
}

impl Parser<'_, '_> {
    fn error(&self, message: &str) -> ExpressionError {
        ExpressionError(format!("Expression \"{}\": {message}", self.text))
    }

    fn skip_ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&mut self, token: &str) -> bool {
        self.skip_ws();
        token.chars().enumerate().all(|(k, c)| self.s.get(self.i + k) == Some(&c))
    }

    fn eat(&mut self, token: &str) -> bool {
        if !self.peek(token) {
            return false;
        }
        self.i += token.chars().count();
        true
    }

    fn expression(&mut self) -> Eval<Value> {
        let c = self.or()?;
        if !self.eat("?") {
            return Ok(c);
        }
        let a = self.expression()?;
        if !self.eat(":") {
            return Err(self.error("expected ':'"));
        }
        let b = self.expression()?;
        Ok(zip3(&c, &a, &b, |x, y, z| if truthy(x) { y } else { z }))
    }

    fn or(&mut self) -> Eval<Value> {
        let mut l = self.and()?;
        while self.eat("||") {
            let r = self.and()?;
            l = zip(&l, &r, |a, b| bit(truthy(a) || truthy(b)));
        }
        Ok(l)
    }

    fn and(&mut self) -> Eval<Value> {
        let mut l = self.compare()?;
        while self.eat("&&") {
            let r = self.compare()?;
            l = zip(&l, &r, |a, b| bit(truthy(a) && truthy(b)));
        }
        Ok(l)
    }

    fn compare(&mut self) -> Eval<Value> {
        let mut l = self.additive()?;
        loop {
            let op: fn(f64, f64) -> bool = if self.eat("==") {
                |a, b| a == b
            } else if self.eat("!=") {
                |a, b| a != b
            } else if self.eat("<=") {
                |a, b| a <= b
            } else if self.eat(">=") {
                |a, b| a >= b
            } else if self.eat("<") {
                |a, b| a < b
            } else if self.eat(">") {
                |a, b| a > b
            } else {
                return Ok(l);
            };
            let r = self.additive()?;
            l = zip(&l, &r, |a, b| bit(op(a, b)));
        }
    }

    fn additive(&mut self) -> Eval<Value> {
        let mut l = self.multiplicative()?;
        loop {
            if self.eat("+") {
                let r = self.multiplicative()?;
                l = zip(&l, &r, |a, b| a + b);
            } else if self.eat("-") {
                let r = self.multiplicative()?;
                l = zip(&l, &r, |a, b| a - b);
            } else {
                return Ok(l);
            }
        }
    }

    fn multiplicative(&mut self) -> Eval<Value> {
        let mut l = self.unary()?;
        loop {
            if self.eat("*") {
                let r = self.unary()?;
                l = zip(&l, &r, |a, b| a * b);
            } else if self.eat("/") {
                let r = self.unary()?;
                l = zip(&l, &r, |a, b| a / b);
            } else if self.eat("%") {
                let r = self.unary()?;
                l = zip(&l, &r, |a, b| a - b * (a / b).trunc());
            } else {
                return Ok(l);
            }
        }
    }

    fn unary(&mut self) -> Eval<Value> {
        if self.eat("-") {
            return Ok(map(&self.unary()?, |x| -x));
        }
        if self.eat("+") {
            return self.unary();
        }
        if self.eat("!") {
            return Ok(map(&self.unary()?, |x| bit(!truthy(x))));
        }
        self.postfix()
    }

    fn at_digit(&self, k: usize) -> bool {
        self.s.get(k).is_some_and(|c| c.is_numeric())
    }

    fn postfix(&mut self) -> Eval<Value> {
        self.skip_ws();
        let mut v = if self.at_digit(self.i) || (self.s.get(self.i) == Some(&'.') && self.at_digit(self.i + 1)) {
            vec![self.number()?]
        } else if self.eat("(") {
            let v = self.expression()?;
            if !self.eat(")") {
                return Err(self.error("expected ')'"));
            }
            v
        } else if self.s.get(self.i).is_some_and(|&c| c.is_alphabetic() || c == '_') {
            let ident = self.identifier()?;
            if self.eat("(") {
                let mut args = Vec::new();
                if !self.eat(")") {
                    loop {
                        args.push(self.expression()?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    if !self.eat(")") {
                        return Err(self.error(&format!("expected ')' after arguments of {ident}")));
                    }
                }
                self.call(&ident, &args)?
            } else if let Some(prop) = self.texture_property(&ident)? {
                vec![prop]
            } else {
                self.resolve_identifier(&ident)?
            }
        } else {
            return Err(match self.s.get(self.i) {
                Some(c) => self.error(&format!("unexpected '{c}'")),
                None => self.error("unexpected end"),
            });
        };
        while self.peek(".") && !self.at_digit(self.i + 1) {
            self.i += 1;
            let sw = self.identifier()?;
            v = self.swizzle(&v, &sw)?;
        }
        Ok(v)
    }

    /// `<texture>.<property>` when the scope knows it; the position is unchanged otherwise.
    fn texture_property(&mut self, texture: &str) -> Eval<Option<f64>> {
        if self.scope.is_none() || !self.peek(".") {
            return Ok(None);
        }
        let save = self.i;
        self.i += 1;
        let member = self.identifier()?;
        let r = self.scope.as_deref_mut().and_then(|s| s.resolve_texture_property(texture, &member));
        if r.is_none() {
            self.i = save;
        }
        Ok(r)
    }

    fn number(&mut self) -> Eval<f64> {
        let start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_numeric() || self.s[self.i] == '.') {
            self.i += 1;
        }
        if self.i < self.s.len() && matches!(self.s[self.i], 'e' | 'E') {
            let save = self.i;
            self.i += 1;
            if self.i < self.s.len() && matches!(self.s[self.i], '+' | '-') {
                self.i += 1;
            }
            if self.at_digit(self.i) {
                while self.at_digit(self.i) {
                    self.i += 1;
                }
            } else {
                self.i = save;
            }
        }
        let text: String = self.s[start..self.i].iter().collect();
        if self.i < self.s.len() && matches!(self.s[self.i], 'f' | 'F' | 'h' | 'H' | 'u' | 'U' | 'l' | 'L') {
            self.i += 1;
        }
        parse_double(&text, Style::Float).ok_or_else(|| self.error(&format!("bad number '{text}'")))
    }

    fn identifier(&mut self) -> Eval<String> {
        self.skip_ws();
        let start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_alphanumeric() || self.s[self.i] == '_') {
            self.i += 1;
        }
        if self.i == start {
            return Err(self.error("expected an identifier"));
        }
        Ok(self.s[start..self.i].iter().collect())
    }

    fn resolve_identifier(&mut self, name: &str) -> Eval<Value> {
        match name {
            "true" => return Ok(vec![1.0]),
            "false" => return Ok(vec![0.0]),
            _ => {}
        }
        self.scope
            .as_deref_mut()
            .and_then(|s| s.resolve_name(name))
            .ok_or_else(|| self.error(&format!("unknown name '{name}'")))
    }

    fn swizzle(&self, v: &[f64], sw: &str) -> Eval<Value> {
        let n = sw.chars().count();
        if n == 0 || n > 4 {
            return Err(self.error(&format!("bad swizzle '.{sw}'")));
        }
        sw.chars()
            .map(|c| {
                let idx = match c {
                    'x' | 'r' => 0,
                    'y' | 'g' => 1,
                    'z' | 'b' => 2,
                    'w' | 'a' => 3,
                    _ => return Err(self.error(&format!("bad swizzle '.{sw}'"))),
                };
                if idx < v.len() {
                    Ok(v[idx])
                } else if v.len() == 1 {
                    // scalar.xxxx
                    Ok(v[0])
                } else {
                    Err(self.error(&format!("swizzle '.{sw}' out of range for a {}-component value", v.len())))
                }
            })
            .collect()
    }

    fn arity(&self, a: &[Value], count: usize, name: &str) -> Eval<()> {
        if a.len() != count {
            return Err(self.error(&format!("{name}() takes {count} argument(s), got {}", a.len())));
        }
        Ok(())
    }

    fn call(&self, name: &str, a: &[Value]) -> Eval<Value> {
        if let Some(v) = self.constructor(name, a)? {
            return Ok(v);
        }
        let one = |f: fn(f64) -> f64| -> Eval<Value> {
            self.arity(a, 1, name)?;
            Ok(map(&a[0], f))
        };
        let two = |f: fn(f64, f64) -> f64| -> Eval<Value> {
            self.arity(a, 2, name)?;
            Ok(zip(&a[0], &a[1], f))
        };
        let three = |f: fn(f64, f64, f64) -> f64| -> Eval<Value> {
            self.arity(a, 3, name)?;
            Ok(zip3(&a[0], &a[1], &a[2], f))
        };
        match name {
            "abs" => one(f64::abs),
            "acos" => one(f64::acos),
            "asin" => one(f64::asin),
            "atan" => one(f64::atan),
            "atan2" => two(f64::atan2),
            "ceil" => one(f64::ceil),
            "clamp" => three(|x, lo, hi| net_min(net_max(x, lo), hi)),
            "cos" => one(f64::cos),
            "cosh" => one(f64::cosh),
            "cross" => {
                self.arity(a, 2, name)?;
                let (x, y) = (&a[0], &a[1]);
                if x.len() != 3 || y.len() != 3 {
                    return Err(self.error("cross() takes two float3"));
                }
                Ok(vec![x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]])
            }
            "degrees" => one(|x| x * 180.0 / std::f64::consts::PI),
            "distance" => {
                self.arity(a, 2, name)?;
                Ok(vec![length(&zip(&a[0], &a[1], |x, y| x - y))])
            }
            "dot" => {
                self.arity(a, 2, name)?;
                Ok(vec![dot(&a[0], &a[1])])
            }
            "exp" => one(f64::exp),
            "exp2" => one(|x| 2f64.powf(x)),
            "floor" => one(f64::floor),
            "fmod" => two(|x, y| x - y * (x / y).trunc()),
            "frac" => one(|x| x - x.floor()),
            "length" => {
                self.arity(a, 1, name)?;
                Ok(vec![length(&a[0])])
            }
            "lerp" => three(|x, y, s| x + (y - x) * s),
            "log" => one(f64::ln),
            "log10" => one(f64::log10),
            "log2" => one(f64::log2),
            "mad" => three(|x, y, z| x * y + z),
            "max" => two(net_max),
            "min" => two(net_min),
            "normalize" => {
                self.arity(a, 1, name)?;
                let l = length(&a[0]);
                Ok(map(&a[0], |x| x / l))
            }
            "pow" => two(f64::powf),
            "radians" => one(|x| x * std::f64::consts::PI / 180.0),
            "round" => one(f64::round_ties_even),
            "rsqrt" => one(|x| 1.0 / x.sqrt()),
            "saturate" => one(|x| clamp(x, 0.0, 1.0)),
            "sign" => {
                self.arity(a, 1, name)?;
                // .NET's Math.Sign throws on NaN, which escaped the evaluator and failed the material
                // (ap_rnd_fix_sign_of_nan); here it is an expression error like any other.
                if a[0].iter().any(|x| x.is_nan()) {
                    return Err(self.error("sign() of NaN"));
                }
                Ok(map(&a[0], |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }))
            }
            "sin" => one(f64::sin),
            "sinh" => one(f64::sinh),
            "smoothstep" => three(|lo, hi, x| {
                let t = clamp((x - lo) / (hi - lo), 0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            }),
            "sqrt" => one(f64::sqrt),
            "step" => two(|y, x| bit(x >= y)),
            "tan" => one(f64::tan),
            "tanh" => one(f64::tanh),
            "trunc" => one(f64::trunc),
            "all" => {
                self.arity(a, 1, name)?;
                Ok(vec![bit(a[0].iter().all(|&x| truthy(x)))])
            }
            "any" => {
                self.arity(a, 1, name)?;
                Ok(vec![bit(a[0].iter().any(|&x| truthy(x)))])
            }
            "srgb_to_linear" => one(srgb_to_linear),
            _ => Err(self.error(&format!("unknown function '{name}'"))),
        }
    }

    /// `float3(...)`, `uint(...)`, ...: `None` when `name` isn't a constructor.
    fn constructor(&self, name: &str, a: &[Value]) -> Eval<Option<Value>> {
        let (base, n) = match name.chars().last().and_then(|c| c.to_digit(10).filter(|_| c.is_ascii_digit())) {
            Some(d) => (&name[..name.len() - 1], d as usize),
            None => (name, 1),
        };
        if !matches!(base, "float" | "half" | "double" | "uint" | "int" | "bool") || !(1..=4).contains(&n) {
            return Ok(None);
        }
        let mut flat: Vec<f64> = a.iter().flatten().copied().collect();
        if flat.len() == 1 && n > 1 {
            flat = vec![flat[0]; n];
        }
        if flat.len() != n {
            return Err(self.error(&format!("{name}() takes {n} components, got {}", flat.len())));
        }
        Ok(Some(match base {
            "uint" => map(&flat, |x| f64::from(net_max(0.0, x.trunc()) as u32)),
            "int" => map(&flat, f64::trunc),
            "bool" => map(&flat, |x| bit(truthy(x))),
            _ => flat,
        }))
    }
}
