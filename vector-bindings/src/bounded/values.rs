//! A parser builds a value or more from each few bytes of its text, so a call
//! takes its text up to a set length. `parse_json` takes a whole event, so its
//! values are counted instead, from the marks outside JSON's strings.

use vrl::compiler::function::ArgumentList;
use vrl::compiler::state::TypeState;
use vrl::compiler::{Context, ExpressionError, Resolved};
use vrl::value::Value;

use super::{Call, MAX_OBJECTS, guards, too_many_objects};

/// The longest text one parse takes, where no shorter limit applies.
const MAX_TEXT: usize = 1 << 20;
/// The longest text `parse_cbor`, `parse_yaml` and a hash literal take, which
/// can build an object from every few bytes.
pub(super) const MAX_TREE_TEXT: usize = 256 << 10;
/// The longest text `parse_key_value`, `parse_logfmt` and grok's `keyvalue`
/// filter take, whose time grows with the square of the keys.
pub(super) const MAX_PAIR_TEXT: usize = 128 << 10;
/// The longest text `parse_regex_all` takes, which builds an object from each
/// match.
const MAX_MATCH_TEXT: usize = 64 << 10;

/// The longest value each of these functions takes.
const LIMITS: [(&str, usize); 21] = [
    ("chunks", MAX_TEXT),
    ("decode_mime_q", MAX_TEXT),
    ("parse_aws_cloudwatch_log_subscription_message", MAX_TEXT),
    ("parse_cbor", MAX_TREE_TEXT),
    ("parse_cef", MAX_TEXT),
    ("parse_csv", MAX_TEXT),
    ("parse_ddtags", MAX_TEXT),
    ("parse_groks", MAX_TEXT),
    ("parse_influxdb", MAX_TEXT),
    ("parse_key_value", MAX_PAIR_TEXT),
    ("parse_logfmt", MAX_PAIR_TEXT),
    ("parse_query_string", MAX_TEXT),
    ("parse_regex_all", MAX_MATCH_TEXT),
    ("parse_ruby_hash", MAX_TREE_TEXT),
    ("parse_syslog", MAX_TEXT),
    ("parse_tokens", MAX_TEXT),
    ("parse_url", MAX_TEXT),
    ("parse_xml", MAX_TEXT),
    ("parse_yaml", MAX_TREE_TEXT),
    ("split", MAX_TEXT),
    ("split_path", MAX_TEXT),
];

pub(super) fn limit(function: &str) -> Option<usize> {
    let found = LIMITS.iter().find(|(name, _)| *name == function);
    found.map(|&(_, most)| most)
}

/// Fail a `value` longer than `most` bytes, before anything parses it.
pub(super) fn within(value: &Value, most: usize, function: &str) -> Result<(), ExpressionError> {
    if value.as_bytes().is_some_and(|text| text.len() > most) {
        return Err(format!("{function}: the value is longer than {most} bytes").into());
    }
    Ok(())
}

/// The most values one JSON document holds, where an object counts as [`OBJECT`].
pub(super) const MAX_VALUES: usize = 750_000;
/// What an object weighs against a plain value.
const OBJECT: usize = 8;

/// The values a JSON document holds, read from the marks outside its strings.
pub(super) fn json_units(text: &[u8]) -> usize {
    // Too short to pass the limit at twice `OBJECT` a byte.
    if text.len() <= MAX_VALUES / (2 * OBJECT) {
        return 0;
    }
    let (mut units, mut in_string) = (1, false);
    let mut bytes = text.iter();
    while let Some(&b) = bytes.next() {
        match b {
            b'\\' if in_string => _ = bytes.next(),
            b'"' => in_string = !in_string,
            _ if in_string => {}
            b'{' => units += OBJECT,
            b'[' => units += 2,
            b',' | b':' => units += 1,
            _ => {}
        }
    }
    units
}

/// Fail a call whose JSON counts past the limit.
pub(super) fn fits(units: usize, function: &str) -> Result<(), ExpressionError> {
    if units > MAX_VALUES {
        let over = format!("{function}: the result counts past the limit of {MAX_VALUES} values");
        return Err(over.into());
    }
    Ok(())
}

/// The values of one call's arguments.
struct Args<'a>(&'a [(&'static str, Value)]);

impl Args<'_> {
    fn get(&self, keyword: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| *k == keyword).map(|(_, v)| v)
    }
}

/// Check the call's arguments, then run vrl's function.
fn checked(
    call: &Call,
    ctx: &mut Context,
    check: impl FnOnce(&Args<'_>) -> Result<(), ExpressionError>,
) -> Resolved {
    let values = call
        .values
        .iter()
        .map(|(keyword, expr)| Ok((*keyword, expr.resolve(ctx)?)))
        .collect::<Result<Vec<_>, ExpressionError>>()?;
    check(&Args(&values))?;
    match &call.once {
        None => call.upstream.resolve(ctx),
        Some(once) => guards::rerun(call.name, Some(once.as_ref()), values, ctx),
    }
}

/// vrl's function, on a value within the call's limit.
pub(super) fn limited(call: &Call, ctx: &mut Context) -> Resolved {
    checked(call, ctx, |args| match args.get("value") {
        Some(value) => within(value, call.limit, call.name),
        None => Ok(()),
    })
}

/// `parse_json`, on a document within the limit on values.
pub(super) fn json(call: &Call, ctx: &mut Context) -> Resolved {
    checked(call, ctx, |args| {
        let Some(text) = args.get("value").and_then(Value::as_bytes) else {
            return Ok(());
        };
        let units = json_units(text);
        // With `max_depth` vrl holds the document in two trees.
        let trees = if args.get("max_depth").is_some() {
            2
        } else {
            1
        };
        fits(units * trees, call.name)
    })
}

/// `to_entries` and `tag_types_externally`, on a value they make no more than the
/// limit of objects from.
pub(super) fn entries(call: &Call, ctx: &mut Context) -> Resolved {
    checked(call, ctx, |args| {
        let made = match args.get("value") {
            Some(value) if call.name == "tag_types_externally" => tagged(value),
            Some(Value::Object(map)) => map.len(),
            Some(Value::Array(items)) => items.len(),
            _ => 0,
        };
        if made > MAX_OBJECTS {
            return Err(too_many_objects(call.name));
        }
        Ok(())
    })
}

/// The values in `value` that `tag_types_externally` puts in an object each.
fn tagged(value: &Value) -> usize {
    match value {
        Value::Object(map) => map.values().map(tagged).sum(),
        Value::Array(items) => items.iter().map(tagged).sum(),
        Value::Null => 0,
        _ => 1,
    }
}

/// The program that reads each argument of a call from the target, for a call
/// whose arguments can't resolve twice. vrl fixes a regex and `whitespace` when
/// it compiles, so those two are written out.
pub(super) fn source(
    state: &TypeState,
    arguments: &ArgumentList,
    keywords: impl Iterator<Item = &'static str>,
) -> String {
    let given = keywords.map(|keyword| {
        let constant = match keyword {
            "pattern" | "whitespace" => arguments
                .optional(keyword)
                .and_then(|expr| expr.resolve_constant(state)),
            _ => None,
        };
        match constant {
            // The parser unescapes `\'` in a regex literal.
            Some(Value::Regex(regex)) => {
                format!("{keyword}: r'{}'", regex.as_str().replace('\'', "\\'"))
            }
            Some(value) if keyword == "whitespace" => {
                let value = value.to_str_lossy().unwrap_or_default();
                format!("{keyword}: \"{value}\"")
            }
            _ => format!("{keyword}: .{keyword}"),
        }
    });
    format!("checked!({})", given.collect::<Vec<_>>().join(", "))
}
