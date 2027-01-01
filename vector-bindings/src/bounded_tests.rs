//! Each bounded function fails an event past its bound and otherwise gives the
//! vrl stdlib's result, its error text included.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use vrl::compiler::prelude::Function;
use vrl::compiler::runtime::Runtime;
use vrl::compiler::state::RuntimeState;
use vrl::compiler::{Program, TimeZone, compile};
use vrl::value::{ObjectMap, Value};

use crate::secrets::EventTarget;

fn program(source: &str, functions: &[Box<dyn Function>]) -> Program {
    compile(source, functions)
        .unwrap_or_else(|e| panic!("compile of {source}: {e:?}"))
        .program
}

/// What a program gives for the event `{"v": v}`, its error text included.
fn run(program: &Program, v: &Value) -> Result<Value, String> {
    let event = Value::Object(ObjectMap::from_iter([("v".into(), v.clone())]));
    let mut target = EventTarget::new(event, BTreeMap::new());
    Runtime::new(RuntimeState::default())
        .resolve(&mut target, program, &TimeZone::default())
        .map_err(|e| e.to_string())
}

fn outcome(source: &str, v: &Value) -> Result<Value, String> {
    run(&program(source, &crate::vrl_functions()), v)
}

fn text(s: impl Into<String>) -> Value {
    Value::from(s.into())
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

/// A marker no error may quote.
const MARK: &str = "kept-out-of-errors";

#[test]
fn each_bounded_function_fails_an_event_past_its_bound() {
    let path = Value::Array(vec![text("a"); 129]);
    let cases: [(&str, Value); 11] = [
        (
            ".x = parse_ruby_hash!(.v)",
            text(hashed(65, (16 << 20) / 65 + 1)),
        ),
        (r#".x = unflatten!(.v, "")"#, object([("a", text(MARK))])),
        (
            ".x = unflatten!(.v)",
            object([(&["a"; 129].join("."), text(MARK))]),
        ),
        (
            ".x = set!({}, .v.path, .v.data)",
            object([("path", path), ("data", text(MARK))]),
        ),
        (
            ".x = set!([], [.v.i], .v.data)",
            object([("i", Value::Integer(100_001)), ("data", text(MARK))]),
        ),
        (
            ".x = parse_ruby_hash!(.v)",
            text(format!(
                "{}\"{MARK}\"{}",
                "{a=>".repeat(129),
                "}".repeat(129)
            )),
        ),
        (
            ".x = parse_xml!(.v)",
            text(format!("{}{MARK}{}", "<a>".repeat(129), "</a>".repeat(129))),
        ),
        (
            r#".x = replace!(.v.a, "a", .v.w)"#,
            object([("a", text("a".repeat(4097))), ("w", text("b".repeat(8192)))]),
        ),
        (
            ".x = join!(.v.a, .v.s)",
            object([
                ("a", Value::Array(vec![text(""); 4098])),
                ("s", text("b".repeat(8192))),
            ]),
        ),
        (
            ". = unnest!(.v.a)",
            object([
                ("a", Value::Array(vec![Value::Integer(1); 512])),
                ("pad", text("b".repeat(64 * 1024))),
            ]),
        ),
        (
            ".x = format_number!(1.5, scale: .v)",
            Value::Integer((32 << 20) + 1),
        ),
    ];
    assert_each_fails(cases);
}

/// Each case fails, and its error quotes nothing from the event.
fn assert_each_fails<const N: usize>(cases: [(&str, Value); N]) {
    let mut passed = Vec::new();
    for (source, v) in cases {
        match outcome(source, &v) {
            Ok(_) => passed.push(source),
            Err(error) => assert!(!error.contains(MARK), "{source}: {error}"),
        }
    }
    assert!(passed.is_empty(), "no bound on {passed:?}");
}

/// `open` and `close` around the marker.
fn nested(open: &str, close: &str, levels: usize) -> String {
    format!("{}\"{MARK}\"{}", open.repeat(levels), close.repeat(levels))
}

const CEF_HEAD: &str = "CEF:0|a|b|c|d|e|f| k=";
const MIME_HEAD: &str = "=?utf-8?Q?a?=";

/// `head` filled out to `len` bytes.
fn sized(head: &str, len: usize) -> String {
    let fill = len - head.len() - MARK.len();
    format!("{head}{MARK}{}", "x".repeat(fill))
}

/// A hash literal `levels` deep and `len` bytes long.
fn hashed(levels: usize, len: usize) -> String {
    let (open, close) = ("{a=>".repeat(levels), "}".repeat(levels));
    let fill = len - open.len() - close.len() - MARK.len() - 2;
    format!("{open}\"{MARK}{}\"{close}", "x".repeat(fill))
}

/// `levels` keys joined into one dotted key.
fn dotted(levels: usize) -> String {
    vec!["a"; levels].join(".")
}

/// Line protocol with `fields` fields and `tag` as its one tag's value.
fn line(tag: &str, fields: usize) -> String {
    let fields: Vec<String> = (0..fields).map(|i| format!("f{i}=1")).collect();
    format!("m,t={tag} {}", fields.join(","))
}

/// `count` namespace declarations on one element.
fn namespaced(count: usize) -> String {
    let declared: String = (0..count).map(|i| format!(" xmlns:a{i}=\"u\"")).collect();
    format!("<r{declared}>{MARK}</r>")
}

#[test]
fn each_grok_filter_and_line_protocol_call_fails_an_event_past_its_bound() {
    assert_each_fails([
        (
            r#".x = parse_groks!(.v, ["%{data::xml}"])"#,
            text(nested("<a>", "</a>", 129)),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::rubyhash}"])"#,
            text(nested("{a=>", "}", 129)),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::rubyhash}"])"#,
            text(hashed(65, (16 << 20) / 65 + 1)),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::array(rubyhash)}"])"#,
            text(format!("[{}]", hashed(65, (16 << 20) / 65))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::array(xml)}"])"#,
            text(format!("[{}]", nested("<a>", "</a>", 129))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::json}"])"#,
            text(format!("{{\"{}\":\"{MARK}\"}}", dotted(129))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::keyvalue}"])"#,
            text(format!("{}={MARK}", dotted(129))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::querystring}"])"#,
            text(format!("{}={MARK}", dotted(129))),
        ),
        (
            r#".x = parse_groks!(.v, [s'%{data::keyvalue("=", "\".")}'])"#,
            text(format!("a.{}={MARK}", "\"a\"".repeat(128))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::json}"])"#,
            text(format!("{{\"a[100001]\":\"{MARK}\"}}")),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::keyvalue}"])"#,
            text(format!("\"a[100001]\"={MARK}")),
        ),
        (".x = parse_xml!(.v)", text(namespaced(4097))),
        (".x = parse_influxdb!(.v)", text(line("a", 632))),
        (
            ".x = parse_influxdb!(.v)",
            text(line(&"b".repeat(65_536), 512)),
        ),
    ]);
}

/// The longest text one parse takes.
const TEXT: usize = 1 << 20;
/// The longest text `parse_cbor`, `parse_yaml` and a hash literal take.
const TREE_TEXT: usize = 256 << 10;
/// The longest text `parse_key_value`, `parse_logfmt` and grok's `keyvalue` take.
const PAIR_TEXT: usize = 128 << 10;
/// The longest text `parse_regex_all` takes.
const MATCH_TEXT: usize = 64 << 10;

/// `head`, then `x` out to `len` bytes, then `tail`.
fn filled(head: &str, len: usize, tail: &str) -> Value {
    let fill = len - head.len() - tail.len();
    text(format!("{head}{}{tail}", "x".repeat(fill)))
}

/// A program, the longest value it takes, and a value of a given length.
type Limited = (&'static str, usize, fn(usize) -> Value);

const LIMITED: [Limited; 25] = [
    (".x = chunks!(.v, 1024)", TEXT, |n| filled("", n, "")),
    (".x = decode_mime_q!(.v)", TEXT, |n| {
        text(sized(MIME_HEAD, n))
    }),
    (
        ".x = parse_aws_cloudwatch_log_subscription_message!(.v)",
        TEXT,
        |n| {
            let head = concat!(
                r#"{"messageType":"DATA_MESSAGE","owner":"o","logGroup":"g","logStream":"s","#,
                r#""subscriptionFilters":["f"],"#,
                r#""logEvents":[{"id":"1","timestamp":0,"message":""#
            );
            filled(head, n, r#""}]}"#)
        },
    ),
    (".x = parse_cbor!(.v)", TREE_TEXT, |n| {
        let mut string = vec![0x7a];
        string.extend(u32::try_from(n - 5).unwrap_or(u32::MAX).to_be_bytes());
        string.resize(n, b'x');
        Value::Bytes(string.into())
    }),
    (".x = parse_cef!(.v)", TEXT, |n| text(sized(CEF_HEAD, n))),
    (".x = parse_csv!(.v)", TEXT, |n| filled("", n, "")),
    (".x = parse_ddtags!(.v)", TEXT, |n| filled("a:", n, "")),
    (r#".x = parse_groks!(.v, ["%{GREEDYDATA:m}"])"#, TEXT, |n| {
        filled("", n, "")
    }),
    (r#".x = parse_groks!(.v, ["%{data::json}"])"#, TEXT, |n| {
        filled(r#"{"a":""#, n, r#""}"#)
    }),
    (
        r#".x = parse_groks!(.v, ["%{data::keyvalue}"])"#,
        PAIR_TEXT,
        |n| filled("a=", n, ""),
    ),
    (
        r#".x = parse_groks!(.v, ["%{data::rubyhash}"])"#,
        TREE_TEXT,
        |n| filled("{a=>\"", n, "\"}"),
    ),
    (".x = parse_influxdb!(.v)", TEXT, |n| {
        filled("m,t=", n, " v=1")
    }),
    (".x = parse_key_value!(.v)", PAIR_TEXT, |n| {
        filled("a=", n, "")
    }),
    (".x = parse_logfmt!(string!(.v))", PAIR_TEXT, |n| {
        filled("a=", n, "")
    }),
    (".x = parse_query_string!(.v)", TEXT, |n| {
        filled("a=", n, "")
    }),
    (".x = parse_regex_all!(.v, r'a')", MATCH_TEXT, |n| {
        filled("", n, "")
    }),
    (".x = parse_ruby_hash!(.v)", TREE_TEXT, |n| {
        filled("{a=>\"", n, "\"}")
    }),
    (".x = parse_syslog!(.v)", TEXT, |n| {
        filled("<13>1 2020-01-01T00:00:00Z h a 1 m - ", n, "")
    }),
    (".x = parse_tokens!(.v)", TEXT, |n| filled("", n, "")),
    (".x = parse_url!(.v)", TEXT, |n| {
        filled("http://h/?a=", n, "")
    }),
    (".x = parse_xml!(.v)", TEXT, |n| filled("<r>", n, "</r>")),
    (".x = parse_yaml!(.v)", TREE_TEXT, |n| filled("a: ", n, "")),
    (r#".x = split!(.v, ",")"#, TEXT, |n| filled("", n, "")),
    (".x = split!(del(.v), r',')", TEXT, |n| filled("", n, "")),
    (".x = split_path(string!(.v))", TEXT, |n| filled("", n, "")),
];

/// A limit on the length of the value one call parses, at it and one past it.
#[test]
fn each_parser_takes_a_value_at_its_length_limit_and_fails_one_past_it() {
    crate::on_vrl_stack(|| {
        let mut wrong = Vec::new();
        for (source, most, event) in LIMITED {
            if let Err(error) = outcome(source, &event(most)) {
                wrong.push(format!("{source} at its limit: {error}"));
            }
            match outcome(source, &event(most + 1)) {
                Ok(_) => wrong.push(format!("{source} past its limit")),
                Err(error) if !error.contains("longer than") => {
                    wrong.push(format!("{source} past its limit: {error}"));
                }
                Err(_) => {}
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// The most values one JSON document holds, where an object counts as 8.
const VALUES: usize = 750_000;

/// A limit on the values one JSON document holds, at it and one past it.
#[test]
fn json_is_taken_to_its_value_limit_and_no_further() {
    let zeros: fn(usize) -> Value = |n| text(format!("[{}]", vec!["0"; n].join(",")));
    let objects: fn(usize) -> Value = |n| text(format!("{{\"a\":[{}]}}", vec!["{}"; n].join(",")));
    let cases = [
        (".x = parse_json!(.v)", VALUES - 2, zeros),
        // A call with `max_depth` counts its document twice.
        (
            ".x = parse_json!(string!(.v), max_depth: 1)",
            VALUES / 2 - 2,
            zeros,
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::json}"])"#,
            (VALUES - 11) / 9,
            objects,
        ),
    ];
    crate::on_vrl_stack(move || {
        for (source, most, event) in cases {
            let at = outcome(source, &event(most));
            assert!(at.is_ok(), "{source}: {at:?}");
            let past = outcome(source, &event(most + 1));
            assert!(
                past.as_ref().is_err_and(|e| e.contains("values")),
                "{source}: {past:?}"
            );
        }
    });
}

const OBJECTS: usize = 93_750;

/// Keys that make ten objects each, to the limit, and `past` that make one more each.
fn deep_keys(past: usize) -> Vec<String> {
    let ten = ".a".repeat(10);
    (0..OBJECTS / 10)
        .map(|i| format!("k{i}{ten}"))
        .chain((0..past).map(|i| format!("z{i}.a")))
        .collect()
}

#[test]
fn keys_make_objects_to_the_limit_and_no_further() {
    let map: fn(usize) -> Value = |past| {
        let fields = deep_keys(past)
            .into_iter()
            .map(|k| (k.into(), Value::from(0)));
        Value::Object(fields.collect())
    };
    let json: fn(usize) -> Value = |past| {
        let fields: Vec<String> = deep_keys(past)
            .iter()
            .map(|k| format!("\"{k}\":0"))
            .collect();
        text(format!("{{{}}}", fields.join(",")))
    };
    let cases = [
        (".x = unflatten!(.v)", map),
        (r#".x = parse_groks!(.v, ["%{data::json}"])"#, json),
    ];
    crate::on_vrl_stack(move || {
        for (source, value) in cases {
            let at = outcome(source, &value(0));
            assert!(at.is_ok(), "{source}: {at:?}");
            let past = outcome(source, &value(1));
            assert!(
                past.as_ref().is_err_and(|e| e.contains("objects")),
                "{source}: {past:?}"
            );
        }
    });
}

#[test]
fn entries_are_made_to_the_limit_and_no_further() {
    let zeros: fn(usize) -> Value = |n| Value::Array(vec![Value::from(0); n]);
    let json: fn(usize) -> Value = |n| text(format!("[{}]", vec!["0"; n].join(",")));
    let cases = [
        (".x = to_entries!(.v)", zeros),
        (".x = to_entries(array!(.v))", zeros),
        (".x = tag_types_externally(.v)", zeros),
        (".x = tag_types_externally(parse_json!(.v))", json),
    ];
    crate::on_vrl_stack(move || {
        for (source, value) in cases {
            let at = outcome(source, &value(OBJECTS));
            assert!(at.is_ok(), "{source}: {at:?}");
            let past = outcome(source, &value(OBJECTS + 1));
            assert!(
                past.as_ref().is_err_and(|e| e.contains("objects")),
                "{source}: {past:?}"
            );
        }
    });
}

/// A program can handle the length error as any other the function returns.
#[test]
fn a_program_can_handle_a_batch_that_is_too_long() {
    let source = "_, err = parse_aws_cloudwatch_log_subscription_message(.v)\nerr";
    let past = outcome(source, &filled("", TEXT + 1, ""));
    let error = past.expect("the program handles the error");
    assert!(error.to_string().contains("longer than"), "{error}");
}

/// Pairs with a tail of the marks the counted parsers split on.
fn marked(r: &mut Rng) -> Value {
    let head = pairs(r, "&");
    let tail = r.joined(&[" ", "/", "'", "\"", "é", "[", ",", ":"], 5);
    text(format!("{head}{tail}"))
}

/// Past the count of element starts, the parser's own depth decides, and each
/// `keyvalue` key is counted apart.
#[test]
fn each_call_takes_an_event_its_count_alone_would_fail() {
    let shallow = format!("{}<b/><b/>{}", "<a>".repeat(127), "</a>".repeat(127));
    let wide = format!("<r>{}</r>", "<a>1</a>".repeat(200));
    let addresses: Vec<String> = (0..60).map(|i| format!("k{i}=10.0.0.1")).collect();
    let cases = [
        (
            r#".x = parse_groks!(.v, [s'%{data::keyvalue("=", "", "", ",")}'])"#,
            text(addresses.join(",")),
        ),
        (".x = parse_xml!(.v)", text(shallow)),
        (".x = parse_xml!(.v)", text(wide.clone())),
        (r#".x = parse_groks!(.v, ["%{data::xml}"])"#, text(wide)),
    ];
    crate::on_vrl_stack(|| {
        for (source, v) in cases {
            let result = outcome(source, &v);
            assert!(result.is_ok(), "{source}: {result:?}");
        }
    });
}

#[test]
fn each_bounded_function_takes_an_event_at_its_bound() {
    let cases: [(&str, Value); 13] = [
        (".x = parse_ruby_hash!(.v)", text(hashed(64, TREE_TEXT))),
        (
            r#".x = parse_groks!(.v, ["%{data::xml}"])"#,
            text(format!("{}1{}", "<a>".repeat(128), "</a>".repeat(128))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::rubyhash}"])"#,
            text(format!("{}1{}", "{a=>".repeat(128), "}".repeat(128))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::json}"])"#,
            text(format!("{{\"{}\":1}}", dotted(128))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::keyvalue}"])"#,
            text(format!("{}=1", dotted(128))),
        ),
        (
            r#".x = parse_groks!(.v, ["%{data::json}"])"#,
            text("{\"a[99999]\":1}"),
        ),
        (".x = parse_influxdb!(.v)", text(line("a", 631))),
        (".x = parse_xml!(.v)", text(namespaced(4096))),
        (
            ".x = unflatten!(.v)",
            object([(&["a"; 128].join("."), Value::Integer(1))]),
        ),
        (".x = set!({}, .v, 1)", Value::Array(vec![text("a"); 128])),
        (".x = set!([], [.v], 1)", Value::Integer(100_000)),
        (
            ".x = parse_ruby_hash!(.v)",
            text(format!("{}1{}", "{a=>".repeat(128), "}".repeat(128))),
        ),
        (
            ".x = parse_xml!(.v)",
            text(format!("{}1{}", "<a>".repeat(128), "</a>".repeat(128))),
        ),
    ];
    // A debug build's frames at the bound overflow a test thread's stack.
    crate::on_vrl_stack(|| {
        for (source, v) in cases {
            let result = outcome(source, &v);
            assert!(result.is_ok(), "{source}: {result:?}");
        }
    });
}

/// The bounds cover a whole call.
#[test]
fn the_bounds_hold_across_one_call() {
    let key = ["a"; 100].join(".");
    let nested = object([(&key, object([(&key, text(MARK))]))]);
    let cases = [
        (".x = unflatten!(.v)", nested),
        (
            ".x = set!([], .v, 1)",
            Value::Array(vec![Value::Integer(60_000); 2]),
        ),
    ];
    let mut passed = Vec::new();
    crate::on_vrl_stack(|| {
        for (source, v) in cases {
            match outcome(source, &v) {
                Ok(_) => passed.push(source),
                Err(error) => assert!(!error.contains(MARK), "{source}: {error}"),
            }
        }
    });
    assert!(passed.is_empty(), "no bound on {passed:?}");
}

/// An object past the byte bound once its keys are joined.
fn under_a_long_key() -> Value {
    let leaves: ObjectMap = (0..8_192)
        .map(|i| (i.to_string().into(), text(MARK)))
        .collect();
    object([(&"k".repeat(4096), Value::Object(leaves))])
}

/// A YAML document past the byte bound.
fn aliased() -> Value {
    let aliases = ["*a"; 512].join(",");
    text(format!(
        "a: &a \"{MARK}{}\"\nb: [{aliases}]",
        "x".repeat(64 * 1024)
    ))
}

/// A YAML document past the byte bound in its keys.
fn aliased_keys() -> Value {
    let maps = ["{*a : 1}"; 512].join(",");
    text(format!("a: &a 1.{}\nb: [{maps}]", "0".repeat(64 * 1024)))
}

#[test]
fn each_function_that_copies_fails_an_event_past_the_byte_bound() {
    let sieved = object([
        ("a", text("ab".repeat(4097))),
        ("w", text("b".repeat(8192))),
    ]);
    let cases: [(&str, Value); 7] = [
        (
            ".x = parse_xml!(.v.a, text_key: string!(.v.w), always_use_text_key: true)",
            object([
                ("a", text(format!("<r>{}</r>", "<a>1</a>".repeat(2048)))),
                ("w", text("k".repeat(8192))),
            ]),
        ),
        (".x = flatten(object!(.v))", under_a_long_key()),
        (".x = encode_logfmt(object!(.v))", under_a_long_key()),
        (".x = encode_key_value(object!(.v))", under_a_long_key()),
        (".x = parse_yaml!(.v)", aliased()),
        (".y = parse_yaml!(.v)", aliased_keys()),
        (
            ".x = sieve!(.v.a, r'a', replace_single: string!(.v.w))",
            sieved,
        ),
    ];
    assert_each_fails(cases);
}

#[test]
fn zip_of_no_arrays_is_empty() {
    assert_eq!(
        outcome(".x = zip!(.v)", &Value::Array(Vec::new())),
        Ok(Value::Array(Vec::new()))
    );
}

/// A seeded xorshift64, so a failing event replays.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap_or(0)
    }

    fn integer(&mut self, n: usize, from: i64) -> Value {
        Value::Integer(i64::try_from(self.below(n)).unwrap_or(0) + from)
    }

    fn float(&mut self, n: usize, over: f64) -> Value {
        let n = u32::try_from(self.below(n)).unwrap_or(0);
        Value::from_f64_or_zero(f64::from(n) / over - 100.0)
    }

    fn pick(&mut self, parts: &[&str]) -> String {
        parts[self.below(parts.len())].to_owned()
    }

    /// Up to `max` picks from `parts`, joined.
    fn joined(&mut self, parts: &[&str], max: usize) -> String {
        let len = self.below(max + 1);
        (0..len).map(|_| self.pick(parts)).collect()
    }

    fn scalar(&mut self) -> Value {
        match self.below(6) {
            0 => Value::Null,
            1 => Value::Boolean(self.below(2) == 0),
            2 => self.integer(20, -5),
            3 => self.float(2000, 8.0),
            _ => text(self.joined(&["a", "b", ".", "_", "1", "é", " "], 6)),
        }
    }

    fn array(&mut self, depth: usize) -> Value {
        Value::Array((0..self.below(4)).map(|_| self.value(depth)).collect())
    }

    fn map(&mut self, depth: usize) -> ObjectMap {
        (0..self.below(5))
            .map(|_| {
                let key = self.joined(&["a", "b", ".", ".", "_"], 5);
                (key.into(), self.value(depth))
            })
            .collect()
    }

    /// A value no more than `depth` containers deep.
    fn value(&mut self, depth: usize) -> Value {
        match self.below(if depth == 0 { 1 } else { 4 }) {
            1 => self.array(depth - 1),
            2 => Value::Object(self.map(depth - 1)),
            _ => self.scalar(),
        }
    }

    /// Markup or a hash literal, sometimes well formed.
    fn document(&mut self, depth: usize, open: &str, close: &str) -> String {
        let mut doc = String::new();
        let deep = self.below(depth);
        for _ in 0..deep {
            doc.push_str(open);
        }
        let _ = write!(doc, "{}", self.below(100));
        for _ in 0..deep {
            doc.push_str(close);
        }
        if self.below(3) == 0 {
            doc.push_str(&self.joined(
                &[
                    "<", ">", "/", "a", "{", "}", "[", "]", "\"", "'", "=>", ",", ":", "\\", "!--",
                    "?",
                ],
                8,
            ));
        }
        doc
    }
}

const EVENTS: usize = 4_000;

type Make = fn(&mut Rng) -> Value;

fn zipped(r: &mut Rng) -> Value {
    // At least one array: the empty case has its own test.
    Value::Array(
        (0..=r.below(3))
            .map(|_| {
                if r.below(8) == 0 {
                    r.scalar()
                } else {
                    r.array(1)
                }
            })
            .collect(),
    )
}

fn two(r: &mut Rng) -> Value {
    object([("a", r.value(2)), ("b", r.value(2))])
}

fn flat(r: &mut Rng) -> Value {
    Value::Object(r.map(3))
}

fn setting(r: &mut Rng) -> Value {
    let path = (0..r.below(4))
        .map(|_| match r.below(8) {
            0 => r.scalar(),
            1..=3 => r.integer(9, -4),
            _ => text(r.pick(&["a", "b", ""])),
        })
        .collect();
    let value = if r.below(2) == 0 {
        Value::Object(r.map(2))
    } else {
        r.array(2)
    };
    object([
        ("value", value),
        ("path", Value::Array(path)),
        ("data", r.value(2)),
    ])
}

fn replacing(r: &mut Rng) -> Value {
    object([
        ("a", text(r.joined(&["a", "b", "1", "é", "."], 12))),
        ("p", text(r.joined(&["a", "b", "1"], 2))),
        (
            "w",
            text(r.joined(&["$", "1", "0", "n", "{", "}", "x", "é"], 6)),
        ),
        ("c", r.integer(5, -2)),
    ])
}

fn joining(r: &mut Rng) -> Value {
    let items = (0..r.below(5))
        .map(|_| {
            if r.below(10) == 0 {
                r.scalar()
            } else {
                text(r.joined(&["a", "é"], 3))
            }
        })
        .collect();
    object([("a", Value::Array(items)), ("s", r.scalar())])
}

fn unnesting(r: &mut Rng) -> Value {
    let a = if r.below(4) == 0 {
        r.value(3)
    } else {
        r.array(2)
    };
    object([("a", a), ("pad", r.value(2))])
}

fn unnesting_deeper(r: &mut Rng) -> Value {
    let b = if r.below(4) == 0 {
        r.value(2)
    } else {
        r.array(2)
    };
    object([("a", object([("b", b), ("pad", r.value(1))]))])
}

fn hash(r: &mut Rng) -> Value {
    text(r.document(5, "{a=>", "}"))
}

fn markup(r: &mut Rng) -> Value {
    text(r.document(5, "<a b=\"1>\">", "</a>"))
}

fn numbered(r: &mut Rng) -> Value {
    let n = match r.below(4) {
        0 => r.integer(10_000_000, -5_000_000),
        1 => r.scalar(),
        _ => r.float(10_000_000, 997.0),
    };
    object([("n", n), ("s", r.integer(40, 0))])
}

fn listed(r: &mut Rng) -> Value {
    Value::Array((0..r.below(4)).map(|_| r.value(3)).collect())
}

fn delimited(r: &mut Rng) -> Value {
    object([
        ("o", Value::Object(r.map(2))),
        ("k", text(r.pick(&["=", ":", "", " "]))),
        ("f", text(r.pick(&[" ", ",", ";;"]))),
    ])
}

fn yaml(r: &mut Rng) -> Value {
    text(r.joined(
        &[
            "a: &x 1\n",
            "b: &y [2, c]\n",
            "c: *x\n",
            "d: *y\n",
            "- ",
            "e: '*'\n",
            "*z",
            "f: !t 1\n",
            "{",
            "}",
            "[",
            "]",
            ": ",
            "\n",
            "  ",
            "3",
            "\u{feff}",
        ],
        7,
    ))
}

/// Keys that read as paths, plain ones and ones that don't parse.
const KEYS: [&str; 8] = ["a", "b", ".", ".", "_", "[1]", "[-2]", "["];

fn json_object(r: &mut Rng) -> Value {
    let mut map = r.map(2);
    for _ in 0..r.below(3) {
        map.insert(r.joined(&KEYS, 4).into(), r.value(2));
    }
    text(serde_json::to_string(&Value::Object(map)).unwrap_or_default())
}

/// Pairs in the form `keyvalue` and `querystring` read, `between` them.
fn pairs(r: &mut Rng, between: &str) -> String {
    let pairs: Vec<String> = (0..r.below(4))
        .map(|_| {
            let key = r.joined(&["a", "b", ".", "[1]", "[", "\"", " "], 4);
            format!("{key}={}", r.joined(&["x", "1", ".", "[2]", "\""], 3))
        })
        .collect();
    pairs.join(between)
}

fn spaced(r: &mut Rng) -> Value {
    text(pairs(r, " "))
}

fn queried(r: &mut Rng) -> Value {
    text(pairs(r, "&"))
}

fn grokked(r: &mut Rng) -> Value {
    let head = r.pick(&["7 ", "x [1,2] ", ""]);
    text(format!("{head}{}", pairs(r, " ")))
}

fn line_protocol(r: &mut Rng) -> Value {
    let lines: Vec<String> = (0..=r.below(3))
        .map(|_| {
            let head = r.pick(&["m", "m,t=1", "m,t=a\\ b,u=2", "# m", ""]);
            let field = r.pick(&["f=1", "g=2i", "h=true", "s=\"x\ny\"", "k=", "f"]);
            let more = r.joined(&[",i=3", ",j=4u", " 1590488773254420000", " "], 2);
            format!("{head} {field}{more}")
        })
        .collect();
    text(lines.join("\n"))
}

fn cef_line(r: &mut Rng) -> Value {
    let head = r.pick(&[
        CEF_HEAD,
        "x CEF:1|v|p|1|2|n|5| ",
        "CEF:0|a|",
        "CEF:0\\q",
        "",
    ]);
    let parts = [
        "a",
        " ",
        "=",
        "|",
        "\\",
        "\\=",
        " cs1Label=l cs1=x",
        "\"",
        "\n",
    ];
    text(format!("{head}{}", r.joined(&parts, 6)))
}

fn mime_words(r: &mut Rng) -> Value {
    let parts = [
        "=?", "?=", "?", "utf-8", "bogus", "Q", "B", "a", "=41", "_", " ",
    ];
    text(r.joined(&parts, 8))
}

#[test]
fn below_the_bounds_each_function_gives_the_stdlib_result() {
    let programs: [(&str, Make); 70] = [
        // A call with a computed argument counts the value and then parses the
        // one it counted.
        (".x = parse_json!(.v)", json_object),
        (".x, .e = parse_json(string!(.v))", json_object),
        (".x = parse_json!(string!(.v), max_depth: 2)", json_object),
        (".x = parse_json!(del(.v), lossy: false)", json_object),
        (".x, .e = parse_key_value(.v)", marked),
        (".x = parse_key_value!(string!(.v))", marked),
        (
            r#".x = parse_key_value!(del(.v), "=", "&", whitespace: "strict", accept_standalone_key: false)"#,
            marked,
        ),
        (".x = parse_logfmt!(string!(.v))", marked),
        (".x = parse_query_string!(string!(.v))", marked),
        (".x = parse_csv!(string!(.v))", marked),
        (r#".x = parse_csv!(string!(.v), delimiter: "&")"#, marked),
        (".x = parse_tokens!(string!(.v))", marked),
        (".x = parse_ddtags!(string!(.v))", marked),
        (r#".x = split!(string!(.v), "&")"#, marked),
        (r#".x = split!(string!(.v), "", limit: 3)"#, marked),
        (r".x = split!(del(.v), r'[=&]')", marked),
        (".x = split_path(string!(.v))", marked),
        (".x = chunks!(string!(.v), 3)", marked),
        (
            r".x = parse_regex_all!(string!(.v), r'(?P<k>a|\')=(x)?')",
            marked,
        ),
        (
            r".x = parse_regex_all!(del(.v), r'(a)|b', numeric_groups: true)",
            marked,
        ),
        (".x, .e = parse_url(string!(.v))", marked),
        (".x, .e = parse_syslog(string!(.v))", marked),
        (".x = parse_cef!(.v)", cef_line),
        (".x, .e = parse_cef(.v)", cef_line),
        (
            ".x = parse_cef!(.v, strict: false, translate_custom_fields: true)",
            cef_line,
        ),
        (".x = decode_mime_q!(.v)", mime_words),
        (".x, .e = decode_mime_q(.v)", mime_words),
        (r#".x = parse_groks!(.v, ["%{data::json}"])"#, json_object),
        (r#".x = parse_groks!(.v, ["%{data::keyvalue}"])"#, spaced),
        (
            r#".x = parse_groks!(.v, ["%{data::querystring}"])"#,
            queried,
        ),
        (r#".x = parse_groks!(.v, ["%{data::rubyhash}"])"#, hash),
        (r#".x = parse_groks!(.v, ["%{data::xml}"])"#, markup),
        (
            r#".x = parse_groks!(.v, ["%{integer:n} %{data::keyvalue}", "%{data:raw} %{data::array}", "%{data::json}"])"#,
            grokked,
        ),
        (".x = parse_influxdb!(.v)", line_protocol),
        (".x = zip!(.v)", zipped),
        (".x, .e = zip(.v)", zipped),
        (".x = zip!(.v.a, .v.b)", two),
        (".x = unflatten!(.v)", flat),
        (r#".x = unflatten!(.v, "_")"#, flat),
        (".x = unflatten!(.v, recursive: false)", flat),
        (r#".x = unflatten!(.v, "..")"#, flat),
        (".x, .e = set(.v.value, .v.path, .v.data)", setting),
        (".x = replace!(.v.a, .v.p, .v.w)", replacing),
        (".x = replace!(.v.a, .v.p, .v.w, count: .v.c)", replacing),
        (
            ".x = replace!(.v.a, r'(a|b)(?P<n>1)?', .v.w, count: .v.c)",
            replacing,
        ),
        (r#".x = replace!(.v.a, "a", "$1-")"#, replacing),
        (".x = join!(.v.a)", joining),
        (".x = join!(.v.a, .v.s)", joining),
        (". = unnest!(.v.a)", unnesting),
        (".x = unnest!(.v.a)", unnesting),
        (". = unnest!(.v.a.b)", unnesting_deeper),
        (".x = parse_ruby_hash!(.v)", hash),
        (".x = parse_xml!(.v)", markup),
        (
            ".x = parse_xml!(.v, include_attr: false, trim: false)",
            markup,
        ),
        (".x = format_number!(.v.n, scale: .v.s)", numbered),
        (
            r#".x = format_number!(.v.n, scale: .v.s, grouping_separator: ",", decimal_separator: ";")"#,
            numbered,
        ),
        (
            r#".x = format_number!(.v.n, grouping_separator: " ")"#,
            numbered,
        ),
        (".x = format_number!(.v.n)", numbered),
        (r#".x = flatten(object!(.v))"#, flat),
        (r#".x = flatten(object!(.v), "__")"#, flat),
        (r#".x = flatten(object!(.v), except: ["a", "b"])"#, flat),
        (r#".x = flatten(array!(.v))"#, listed),
        (r#".x = encode_logfmt(object!(.v))"#, flat),
        (r#".x = encode_key_value(object!(.v))"#, flat),
        (r#".x = encode_key_value(object!(.v), ["b", "a"])"#, flat),
        (
            r#".x = encode_key_value(object!(.v.o), key_value_delimiter: string!(.v.k), field_delimiter: string!(.v.f), flatten_boolean: true)"#,
            delimited,
        ),
        (r#".x = parse_yaml!(.v)"#, yaml),
        (r#".x, .e = parse_yaml(.v)"#, yaml),
        (r#".x = sieve!(.v.a, r'[ab]')"#, replacing),
        (
            r#".x = sieve!(.v.a, r'[ab]+', replace_single: string!(.v.p), replace_repeated: string!(.v.w))"#,
            replacing,
        ),
    ];
    let reference_functions = vrl::stdlib::all();
    let bounded_functions = crate::vrl_functions();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut differ = Vec::new();
    for (source, make) in programs {
        let reference = program(source, &reference_functions);
        let ours = program(source, &bounded_functions);
        let (mut values, mut errors) = (0, 0);
        for _ in 0..EVENTS {
            let v = make(&mut rng);
            let want = run(&reference, &v);
            let got = run(&ours, &v);
            if want.is_ok() {
                values += 1;
            } else {
                errors += 1;
            }
            if want != got {
                differ.push(format!(
                    "{source}: {v:?}\n  stdlib {want:?}\n  ours {got:?}"
                ));
                break;
            }
        }
        println!("{source}: {values} values, {errors} errors");
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}
