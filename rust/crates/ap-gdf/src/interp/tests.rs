use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;
use crate::parse::parse_source;

/// A host that logs each call as `method(arg, arg)` and answers `Echo` with its first argument.
#[derive(Default)]
struct Log {
    calls: RefCell<Vec<String>>,
}

impl Host for Log {
    fn invoke(self: Rc<Self>, method: &str, args: &[Value]) -> std::result::Result<Value, HostError> {
        let args: Vec<String> = args.iter().map(|a| a.as_str().to_string()).collect();
        self.calls.borrow_mut().push(format!("{method}({})", args.join(", ")));
        match method {
            "Echo" => Ok(Value::from(args.first().cloned().unwrap_or_default())),
            "Fail" => Err(HostError("host said no".into())),
            _ => Ok(Value::Null),
        }
    }

    fn type_name(&self) -> &'static str {
        "Test.Log"
    }
}

fn program(src: &str) -> Program {
    let mut p = Program::default();
    parse_source(src, &mut p).unwrap();
    p
}

/// Runs GenerateUI(A) and returns the host's log and any warning.
fn exec(src: &str) -> (Vec<String>, Vec<String>) {
    let p = program(src);
    let log = Rc::new(Log::default());
    let mut warnings = Vec::new();
    run(&p, "GenerateUI", log.clone(), &mut |w| warnings.push(w.to_owned()));
    let calls = log.calls.borrow().clone();
    (calls, warnings)
}

fn generate_ui(body: &str) -> (Vec<String>, Vec<String>) {
    exec(&format!("void GenerateUI( asset A ) {{ {body} }}"))
}

#[test]
fn string_declarations_convert_and_concatenation_prints_numbers() {
    let (calls, w) = generate_ui(
        "for ( int i = 0; i < 2; i++ ) { string Digit = i; if ( i < 10 ) Digit = \"0\" + i; A.Key( \"cg\" + Digit + \"_x\" ); } \
         string f = 2.5; A.Key( f + 1 ); A.Key( 1 + 2 + \"x\" ); A.Key( \"x\" + true ); A.Key( 7 / 2 ); A.Key( 7 / 2.0 );",
    );
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(calls, ["Key(cg00_x)", "Key(cg01_x)", "Key(2.51)", "Key(3x)", "Key(x1)", "Key(3)", "Key(3.5)"]);
}

#[test]
fn switch_falls_through_until_break_and_finds_default() {
    let (calls, _) = generate_ui(
        "for ( int i = 0; i < 4; i++ ) { switch ( i ) { case 0: A.S( \"zero\" ); case 1: A.S( \"one\" ); break; \
         default: A.S( \"other\" ); case 3: A.S( \"three\" ); } }",
    );
    assert_eq!(calls, ["S(zero)", "S(one)", "S(one)", "S(other)", "S(three)", "S(three)"]);
}

#[test]
fn loops_break_continue_and_return() {
    let (calls, _) = exec(
        "int First( array<int> a ) { for ( uint i = 0; i < a.length(); i++ ) { if ( a[i] > 2 ) return a[i]; } return -1; }\n\
         void GenerateUI( asset A ) { int n = 0; while ( true ) { n++; if ( n < 3 ) continue; if ( n > 5 ) break; A.N( n ); } \
         array<int> xs = { 1, 2, 5, 9 }; A.F( First( xs ) ); A.F( First( { 0 } ) ); A.L( xs.length ); }",
    );
    assert_eq!(calls, ["N(3)", "N(4)", "N(5)", "F(5)", "F(-1)", "L(4)"]);
}

#[test]
fn arrays_are_shared_references() {
    let (calls, _) = generate_ui(
        "array<string> a = { \"x\" }; array<string> b = a; b.insertLast( \"y\" ); A.N( a.length() ); \
         a[0] = \"z\"; A.V( b[0] ); A.V( a[9] ); a.removeAt( 0 ); A.V( b[0] );",
    );
    assert_eq!(calls, ["N(2)", "V(z)", "V()", "V(y)"]);
}

#[test]
fn oddities_are_kept() {
    // `a[i]++` steps nothing; an unknown function's arguments are never evaluated; casts read only their first
    // argument; an undeclared assignment defines a variable in the current scope.
    let (calls, _) = generate_ui(
        "array<int> a = { 1 }; a[0]++; A.V( a[0] ); Unknown( A.Never() ); A.V( int( \"12x\", A.Never() ) ); \
         { y = 4; A.V( y ); } A.V( y ); A.V( float( \"2.5\" ) + 1 ); A.V( string( 3 ) + 1 );",
    );
    assert_eq!(calls, ["V(1)", "V(12)", "V(4)", "V()", "V(3.5)", "V(31)"]);
}

#[test]
fn compound_assignment_builds_long_strings() {
    let (calls, w) = generate_ui(
        "string s = \"\"; for ( int i = 0; i < 100; i++ ) s += \"ab|\"; A.L( s.Length() ); A.E( s == \"\" );",
    );
    assert!(w.is_empty());
    assert_eq!(calls, ["L(300)", "E(0)"]);
}

#[test]
fn ternary_unary_and_comparisons() {
    let (calls, _) = generate_ui(
        "A.V( 1 < 2 ? \"y\" : \"n\" ); A.V( !0 ); A.V( -\"3\" ); A.V( -2.5 ); A.V( \"10\" > 9 ); A.V( \"abc\" == \"abc\" ); \
         A.V( true == 2 ); A.V( 5 % 3 ); A.V( 1 / 0 );",
    );
    assert_eq!(calls, ["V(y)", "V(1)", "V(-3)", "V(-2.5)", "V(1)", "V(1)", "V(1)", "V(2)", "V(0)"]);
}

#[test]
fn runtime_errors_warn_once_and_keep_what_ran() {
    let (calls, w) = generate_ui("A.V( 1 ); A.V( \"x\".Left( -1 ) ); A.V( 2 );");
    assert_eq!(calls, ["V(1)"]);
    assert_eq!(
        w,
        [
            "runtime error in GenerateUI: length ('-1') must be a non-negative value. (Parameter 'length')\r\nActual value was -1."
        ]
    );
    let (_, w) = generate_ui("A.Fail();");
    assert_eq!(w, ["runtime error in GenerateUI: host said no"]);
    let (_, w) = exec("void Other() {}");
    assert_eq!(w, ["runtime error in GenerateUI: no GenerateUI function"]);
}

#[test]
fn iteration_cap_and_call_depth() {
    let (_, w) = generate_ui("for ( ;; ) {}");
    assert_eq!(w, ["runtime error in GenerateUI: iteration cap exceeded"]);
    let (_, w) = exec("void R( asset A ) { A.X(); R( A ); } void GenerateUI( asset A ) { R( A ); }");
    assert_eq!(w, ["runtime error in GenerateUI: max call depth exceeded"]);
    // Exactly 96 nested calls are allowed.
    let (_, w) = exec(
        "int R( int n ) { if ( n <= 1 ) return 0; return R( n - 1 ); } void GenerateUI( asset A ) { int x = 0; x = R( 96 ); A.V( x ); }",
    );
    assert!(w.is_empty(), "{w:?}");
}

#[test]
fn memoised_pure_calls_charge_their_cost() {
    // Each call loops 1000 times; 2001 calls pass the 2,000,000-step cap even though all but one are memo hits.
    let src = "int Spin( int n ) { int s = 0; for ( int i = 0; i < n; i++ ) s += 1; return s; }\n\
               void GenerateUI( asset A ) { int t = 0; for ( int k = 0; k < LIMIT; k++ ) t += Spin( 1000 ); A.T( t ); }";
    let (calls, w) = exec(&src.replace("LIMIT", "1990"));
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(calls, ["T(1990000)"]);
    let (_, w) = exec(&src.replace("LIMIT", "2001"));
    assert_eq!(w, ["runtime error in GenerateUI: iteration cap exceeded"]);
}

#[test]
fn globals_and_parameter_defaults() {
    let (calls, _) = exec(
        "int Count = 2; string Name;\n\
         string Pad( string s, int n = Count + 1, bool b ) { return s + n + b; }\n\
         void GenerateUI( asset A ) { A.V( Pad( \"x\" ) ); Count = 5; A.V( Pad( \"y\", 1 ) ); A.V( Name + \"!\" ); }",
    );
    assert_eq!(calls, ["V(x30)", "V(y10)", "V(!)"]);
}

#[test]
fn call_runs_generate_ui_quietly_first_and_answers_global_functions() {
    let p = program(
        "int Seen = 0;\n\
         void GenerateUI( asset A ) { Seen = 7; MessageBox( \"quiet\", \"OK\" ); A.Gen(); }\n\
         void Click( asset A, const string& param ) { A.Got( Seen, param ); A.Echo( MessageBox( \"hi \" + param, \"YESNO\" ) ); }",
    );
    let asset = Rc::new(Log::default());
    let functions = Rc::new(Log::default());
    let generated = Rc::new(Log::default());
    let err =
        call(&p, "Click", asset.clone(), functions.clone(), Some(generated.clone()), None, vec![Value::from("5")]);
    assert_eq!(err, None);
    assert_eq!(*generated.calls.borrow(), ["Gen()"]);
    assert_eq!(*functions.calls.borrow(), ["MessageBox(hi 5, YESNO)"]);
    assert_eq!(*asset.calls.borrow(), ["Got(7, 5)", "Echo()"]);
    let err = call(&p, "Missing", asset, functions, None, None, vec![]);
    assert_eq!(err.as_deref(), Some("no Missing function"));
}

#[test]
fn overdue_stops_loops_and_recursion() {
    let p = program(
        "void Spin( asset A, const string& p ) { for ( ;; ) {} }\n\
         int Fan( int d ) { if ( d == 0 ) return 1; return Fan( d - 1 ) + Fan( d - 1 ); }\n\
         void Recurse( asset A, const string& p ) { Fan( 40 ); }",
    );
    let polls = Cell::new(0);
    let overdue = || {
        polls.set(polls.get() + 1);
        polls.get() > 3
    };
    let host = Rc::new(Log::default());
    let err = call(&p, "Spin", host.clone(), host.clone(), None, Some(&overdue), vec![]);
    assert_eq!(err.as_deref(), Some("the script ran past its time limit"));
    polls.set(0);
    let err = call(&p, "Recurse", host.clone(), host, None, Some(&overdue), vec![]);
    assert_eq!(err.as_deref(), Some("the script ran past its time limit"));
}

#[test]
fn huge_strings_stop_the_run() {
    let (_, w) = generate_ui("string s = \"x\"; for ( int i = 0; i < 25; i++ ) s = s + s; A.V( s.Length() );");
    assert_eq!(w, ["runtime error in GenerateUI: the script built a string over 16M characters"]);
}
