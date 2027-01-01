//! vrl functions with a bound on what one call builds.
//!
//! Each one compiles the function it replaces first, so a program's types and
//! diagnostics are that function's. Past its bound a call returns an error, and
//! below it the result is the same.
//!
//! A parser takes its value up to a set length (`values.rs`), and a count that
//! stands in for a parser may only count too many.

mod guards;
mod values;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use vrl::compiler::expression::{Expr, FunctionExpression, Query, Target as QueryTarget};
use vrl::compiler::function::{ArgumentList, Compiled, Example, FunctionCompileContext, Parameter};
use vrl::compiler::state::TypeState;
use vrl::compiler::value::ValueError;
use vrl::compiler::{Context, Expression, ExpressionError, Function, Resolved, TypeDef};
use vrl::core::encode_key_value;
use vrl::datadog_grok::parse_grok_rules::GrokRule;
use vrl::diagnostic::DiagnosticMessage;
use vrl::parsing::ruby_hash::parse_ruby_hash;
use vrl::parsing::xml::{Document, Node as XmlNode, ParseOptions, XML_RE, parse_xml};
use vrl::path::{OwnedSegment, OwnedTargetPath, OwnedValuePath};
use vrl::value::{KeyString, Kind, ObjectMap, Value, kind::Collection};

/// The most levels of nesting one call builds or reads from an event.
const MAX_DEPTH: usize = 128;
/// The most elements one `set` call adds to arrays ahead of the ones it sets.
const MAX_PADDING: usize = 100_000;
/// The most bytes one call builds.
const MAX_BYTES: usize = 32 << 20;
/// The most `xmlns` one document holds, since each element that declares a
/// namespace takes a copy of every one it inherits.
const MAX_NAMESPACES: usize = 4096;
/// The most depth times length, in bytes, one hash literal holds.
const MAX_DEPTH_BYTES: usize = 16 << 20;
/// The most objects one call builds from its value's items or the parts of its
/// keys, each weighing 8 of the values a record may hold.
const MAX_OBJECTS: usize = values::MAX_VALUES / 8;

/// One bounded function's result, from the call's arguments.
type Run = fn(&Call, &mut Context) -> Resolved;

const BOUNDED: [(&str, Run); 18] = [
    ("decode_mime_q", guards::mime_q),
    ("encode_key_value", key_value),
    ("encode_logfmt", logfmt),
    ("flatten", flatten),
    ("format_number", format_number),
    ("join", join),
    ("parse_cef", guards::cef),
    ("parse_groks", guards::groks),
    ("parse_influxdb", guards::influxdb),
    ("parse_ruby_hash", ruby_hash),
    ("parse_xml", xml),
    ("parse_yaml", yaml),
    ("replace", replace),
    ("set", set),
    ("sieve", sieve),
    ("unflatten", unflatten),
    ("unnest", unnest),
    ("zip", zip),
];

/// `functions` with each one that has a bounded version replaced by it.
pub(crate) fn bound(functions: Vec<Box<dyn Function>>) -> Vec<Box<dyn Function>> {
    functions
        .into_iter()
        .map(|upstream| {
            let name = upstream.identifier();
            let own = BOUNDED.iter().find(|(bounded, _)| *bounded == name);
            let limit = values::limit(name);
            // A function with no run of its own is vrl's once its value passes.
            let (run, checked) = match own {
                _ if name == "parse_json" => (values::json as Run, true),
                _ if matches!(name, "to_entries" | "tag_types_externally") => {
                    (values::entries as Run, true)
                }
                Some(&(_, run)) => (run, false),
                None if limit.is_some() => (values::limited as Run, true),
                None => return upstream,
            };
            Box::new(Bounded {
                upstream: Arc::from(upstream),
                run,
                checked,
                limit: limit.unwrap_or(usize::MAX),
            }) as Box<dyn Function>
        })
        .collect()
}

/// The function `upstream`, with its calls run by `run`.
#[derive(Debug)]
struct Bounded {
    upstream: Arc<dyn Function>,
    run: Run,
    /// Whether `run` checks the call's arguments and hands them to `upstream`.
    checked: bool,
    /// The longest value the function takes.
    limit: usize,
}

impl Function for Bounded {
    fn identifier(&self) -> &'static str {
        self.upstream.identifier()
    }

    fn description(&self) -> &'static str {
        self.upstream.description()
    }

    fn category(&self) -> &'static str {
        self.upstream.category()
    }

    fn internal_failure_reasons(&self) -> &'static [&'static str] {
        self.upstream.internal_failure_reasons()
    }

    fn return_kind(&self) -> u16 {
        self.upstream.return_kind()
    }

    fn return_rules(&self) -> &'static [&'static str] {
        self.upstream.return_rules()
    }

    fn notices(&self) -> &'static [&'static str] {
        self.upstream.notices()
    }

    fn pure(&self) -> bool {
        self.upstream.pure()
    }

    fn examples(&self) -> &'static [Example] {
        self.upstream.examples()
    }

    fn parameters(&self) -> &'static [Parameter] {
        self.upstream.parameters()
    }

    fn compile(
        &self,
        state: &TypeState,
        ctx: &mut FunctionCompileContext,
        arguments: ArgumentList,
    ) -> Compiled {
        let query = match self.upstream.identifier() {
            "unnest" => Some(arguments.required_query("path")?),
            _ => None,
        };
        // The compiler reports an `except` that isn't a list of constant strings.
        let except = match self.upstream.identifier() {
            "flatten" => arguments
                .optional_array("except")?
                .unwrap_or_default()
                .iter()
                .filter_map(|name| name.resolve_constant(state))
                .filter_map(|name| {
                    name.try_bytes_utf8_lossy()
                        .ok()
                        .map(|n| n.into_owned().into())
                })
                .collect(),
            _ => Vec::new(),
        };
        let patterns = match self.upstream.identifier() {
            "parse_groks" => guards::Patterns::read(state, &arguments),
            _ => None,
        };
        let values: Vec<_> = self
            .upstream
            .parameters()
            .iter()
            .filter_map(|p| Some((p.keyword, arguments.optional(p.keyword)?)))
            .collect();
        // A checked call resolves its arguments to check them, so where one
        // can't resolve twice the function reads the values checked.
        // `parse_groks` reads its patterns once, when compiled, so only its value counts.
        let groks = self.upstream.identifier() == "parse_groks";
        let steady = values
            .iter()
            .filter(|(k, _)| !groks || *k == "value")
            .all(|(k, _)| resolves_again_alike(&arguments.required_expr(k)));
        let program = (self.checked && !steady).then(|| {
            let keywords = values.iter().map(|(k, _)| *k);
            values::source(state, &arguments, keywords)
        });
        let upstream = self.upstream.compile(state, ctx, arguments)?;
        let once = match program {
            None => None,
            Some(program) => {
                let capture = |source: &str| guards::capture(Arc::clone(&self.upstream), source);
                // A function that can't fail takes no `!`.
                let compiled = capture(&program).or_else(|| capture(&program.replacen('!', "", 1)));
                let failed = || {
                    let name = self.upstream.identifier();
                    let reason = format!("{name}: the function can't be run");
                    Box::new(ExpressionError::from(reason)) as Box<dyn DiagnosticMessage>
                };
                Some(compiled.ok_or_else(failed)?)
            }
        };
        let rules = patterns.and_then(|patterns| patterns.rules()).map(|rules| {
            let needed = guards::checks(&rules);
            (Arc::new(rules), needed)
        });
        Ok(Call {
            run: self.run,
            name: self.upstream.identifier(),
            limit: self.limit,
            steady,
            values,
            query,
            except,
            once,
            rules,
            upstream,
        }
        .into())
    }
}

/// One compiled call: its arguments, and the replaced function's expression for
/// the call's type.
#[derive(Clone, Debug)]
struct Call {
    run: Run,
    name: &'static str,
    limit: usize,
    /// Whether every argument resolves alike a second time.
    steady: bool,
    values: Vec<(&'static str, Box<dyn Expression>)>,
    query: Option<Query>,
    except: Vec<KeyString>,
    /// The function compiled to read a checked call's values, where the call's
    /// arguments can't resolve twice.
    once: Option<Box<dyn Expression>>,
    /// `parse_groks`'s compiled patterns and what their filters need checked.
    rules: Option<(Arc<Vec<GrokRule>>, guards::Checks)>,
    upstream: Box<dyn Expression>,
}

/// `expr` gives the same value and changes nothing when it resolves twice: a
/// literal, a variable, or a path into the event or its metadata.
fn resolves_again_alike(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_) | Expr::Variable(_) => true,
        Expr::Query(query) => matches!(
            query.target(),
            QueryTarget::External(_) | QueryTarget::Internal(_)
        ),
        _ => false,
    }
}

impl Call {
    /// The argument's value, `None` where the call leaves it out.
    fn optional(&self, ctx: &mut Context, keyword: &str) -> Result<Option<Value>, ExpressionError> {
        self.values
            .iter()
            .find(|(k, _)| *k == keyword)
            .map(|(_, expr)| expr.resolve(ctx))
            .transpose()
    }

    /// A required argument's value. The compiler rejects a call without it.
    fn get(&self, ctx: &mut Context, keyword: &str) -> Resolved {
        Ok(self.optional(ctx, keyword)?.unwrap_or(Value::Null))
    }
}

impl FunctionExpression for Call {
    fn resolve(&self, ctx: &mut Context) -> Resolved {
        (self.run)(self, ctx)
    }

    fn type_def(&self, state: &TypeState) -> TypeDef {
        self.upstream.type_def(state)
    }
}

fn too_deep(function: &str) -> ExpressionError {
    format!("{function}: nests past the {MAX_DEPTH}-level limit").into()
}

fn too_large(function: &str) -> ExpressionError {
    format!("{function}: the result would be larger than {MAX_BYTES} bytes").into()
}

fn too_many_objects(function: &str) -> ExpressionError {
    format!("{function}: more than {MAX_OBJECTS} objects to build").into()
}

fn too_padded(function: &str) -> ExpressionError {
    format!("{function}: more than {MAX_PADDING} elements added ahead of the ones set").into()
}

fn zip(call: &Call, ctx: &mut Context) -> Resolved {
    let first = call.get(ctx, "array_0")?;
    if let Some(second) = call.optional(ctx, "array_1")? {
        let pairs = first.try_array()?.into_iter().zip(second.try_array()?);
        return Ok(Value::Array(
            pairs.map(|(a, b)| Value::Array(vec![a, b])).collect(),
        ));
    }
    let arrays = first
        .try_array()?
        .into_iter()
        .map(Value::try_array)
        .collect::<Result<Vec<_>, _>>()?;
    let rows = arrays.iter().map(Vec::len).min().unwrap_or(0);
    let mut columns: Vec<_> = arrays.into_iter().map(Vec::into_iter).collect();
    let row = |_| Value::Array(columns.iter_mut().filter_map(Iterator::next).collect());
    Ok(Value::Array((0..rows).map(row).collect()))
}

/// A key's path: the value at it, and the keys under it.
#[derive(Default)]
struct Node {
    value: Option<Value>,
    under: BTreeMap<KeyString, Self>,
}

/// `map` with each key split on `separator` into nested objects. `levels` is how
/// much further the keys may nest.
fn nest(
    map: ObjectMap,
    separator: &str,
    recursive: bool,
    levels: usize,
    made: &mut usize,
) -> Result<ObjectMap, ExpressionError> {
    let mut root = Node::default();
    for (key, value) in map {
        let mut parts = key.split(separator);
        let mut node = root
            .under
            .entry(parts.next().unwrap_or("").into())
            .or_default();
        for (depth, part) in parts.enumerate() {
            if depth >= levels {
                return Err(too_deep("unflatten"));
            }
            *made += 1;
            if *made > MAX_OBJECTS {
                return Err(too_many_objects("unflatten"));
            }
            node = node.under.entry(part.into()).or_default();
        }
        node.value = Some(value);
    }
    build(root.under, separator, recursive, levels, made)
}

/// The object for `nodes`. A key that has keys under it drops its own value.
fn build(
    nodes: BTreeMap<KeyString, Node>,
    separator: &str,
    recursive: bool,
    levels: usize,
    made: &mut usize,
) -> Result<ObjectMap, ExpressionError> {
    let mut object = ObjectMap::new();
    for (key, node) in nodes {
        let value = if node.under.is_empty() {
            match node.value.unwrap_or(Value::Null) {
                Value::Object(map) if recursive => {
                    let below = levels.saturating_sub(1);
                    Value::Object(nest(map, separator, recursive, below, made)?)
                }
                value => value,
            }
        } else {
            // `nest` caps how far `under` goes, so `levels` is at least one here.
            let below = levels.saturating_sub(1);
            let under = build(node.under, separator, recursive, below, made)?;
            Value::Object(under)
        };
        object.insert(key, value);
    }
    Ok(object)
}

fn unflatten(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    let separator = call.optional(ctx, "separator")?;
    let recursive = call.optional(ctx, "recursive")?;
    let separator = separator.map_or_else(
        || Ok(".".into()),
        |s| s.try_bytes_utf8_lossy().map(Cow::into_owned),
    )?;
    let recursive = recursive.map_or(Ok(true), Value::try_boolean)?;
    let map = value.try_object()?;
    if separator.is_empty() {
        return Err("unflatten: the separator must not be empty".into());
    }
    Ok(Value::Object(nest(
        map,
        &separator,
        recursive,
        MAX_DEPTH - 1,
        &mut 0,
    )?))
}

/// Fail a `path` that nests past the bound, or that pads an array of `value`
/// past it.
fn bounded_path(value: &Value, path: &OwnedValuePath) -> Result<(), ExpressionError> {
    if path.segments.len() > MAX_DEPTH {
        return Err(too_deep("set"));
    }
    let mut current = Some(value);
    let mut padding = 0_usize;
    for segment in &path.segments {
        current = match segment {
            OwnedSegment::Field(field) => current
                .and_then(Value::as_object)
                .and_then(|map| map.get(field.as_str())),
            OwnedSegment::Index(index) => {
                let array = current.and_then(Value::as_array);
                let len = array.map_or(0, <[Value]>::len);
                let needed = index
                    .unsigned_abs()
                    .saturating_add(usize::from(*index >= 0));
                padding = padding.saturating_add(needed.saturating_sub(len.saturating_add(1)));
                if padding > MAX_PADDING {
                    return Err(too_padded("set"));
                }
                let at = if *index >= 0 {
                    Some(index.unsigned_abs())
                } else {
                    len.checked_sub(index.unsigned_abs())
                };
                array.zip(at).and_then(|(array, at)| array.get(at))
            }
        };
    }
    Ok(())
}

fn set(call: &Call, ctx: &mut Context) -> Resolved {
    let path = call.get(ctx, "path")?;
    let mut value = call.get(ctx, "value")?;
    let data = call.get(ctx, "data")?;
    let segments = match path {
        Value::Array(segments) => segments,
        other => {
            return Err(ValueError::Expected {
                got: other.kind(),
                expected: Kind::array(Collection::any()) | Kind::bytes(),
            }
            .into());
        }
    };
    let path = OwnedValuePath::try_from(segments)?;
    bounded_path(&value, &path)?;
    value.insert(&path, data);
    Ok(value)
}

/// The deepest `{` or `[` nesting in a hash literal, quoted text apart.
fn bracket_depth(text: &str) -> usize {
    let (mut depth, mut deepest, mut quote) = (0_usize, 0, None);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(_), '\\') => {
                chars.next();
            }
            (Some(open), _) if c == open => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '{' | '[') => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            (None, '}' | ']') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Fail a hash literal `depth` levels deep that nests past the bound, or whose
/// depth times length does.
fn hash_fits(text: &str, depth: usize, function: &str) -> Result<(), ExpressionError> {
    if depth > MAX_DEPTH {
        return Err(too_deep(function));
    }
    // A literal nested less than eight deep counts as eight.
    if depth.max(8).saturating_mul(text.len()) > MAX_DEPTH_BYTES {
        let over = format!("{function}: depth times length is past {MAX_DEPTH_BYTES}");
        return Err(over.into());
    }
    Ok(())
}

fn ruby_hash(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    values::within(&value, call.limit, call.name)?;
    let text = value.try_bytes_utf8_lossy()?;
    hash_fits(&text, bracket_depth(&text), "parse_ruby_hash")?;
    parse_ruby_hash(&text)
}

/// The `<`s that a name can follow, at least one for each element.
fn element_starts(text: &str) -> usize {
    text.as_bytes()
        .windows(2)
        .filter(|w| w[0] == b'<' && !matches!(w[1], b'/' | b'!' | b'?'))
        .count()
}

/// Fail a document that declares too many namespaces or nests past the bound.
fn xml_fits(text: &str, trim: bool, function: &str) -> Result<(), ExpressionError> {
    if text.matches("xmlns").count() > MAX_NAMESPACES {
        return Err(format!("{function}: more than {MAX_NAMESPACES} namespaces declared").into());
    }
    if element_starts(text) <= MAX_DEPTH {
        return Ok(());
    }
    // vrl's own parser, on the text vrl gives it, has the real depth.
    let read = if trim {
        XML_RE.replace_all(text, "><")
    } else {
        Cow::Borrowed(text)
    };
    // A document it can't read fails vrl's parse the same way.
    let Ok(document) = Document::parse(&read) else {
        return Ok(());
    };
    let mut open = vec![(document.root(), 0_usize)];
    while let Some((node, depth)) = open.pop() {
        if depth > MAX_DEPTH {
            return Err(too_deep(function));
        }
        let under = node.children().filter(XmlNode::is_element);
        open.extend(under.map(|child| (child, depth + 1)));
    }
    Ok(())
}

fn xml(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    values::within(&value, call.limit, call.name)?;
    let options = ParseOptions {
        trim: call.optional(ctx, "trim")?,
        include_attr: call.optional(ctx, "include_attr")?,
        attr_prefix: call.optional(ctx, "attr_prefix")?,
        text_key: call.optional(ctx, "text_key")?,
        always_use_text_key: call.optional(ctx, "always_use_text_key")?,
        parse_bool: call.optional(ctx, "parse_bool")?,
        parse_null: call.optional(ctx, "parse_null")?,
        parse_number: call.optional(ctx, "parse_number")?,
    };
    // The most bytes one key name adds to each element or attribute.
    let longest = [&options.attr_prefix, &options.text_key]
        .into_iter()
        .filter_map(|name| name.as_ref().and_then(Value::to_str_lossy))
        .map(|name| name.len())
        .max()
        .unwrap_or(0);
    let text = value.try_bytes_utf8_lossy()?;
    let trim = options.trim.as_ref().and_then(Value::as_boolean);
    xml_fits(&text, trim.unwrap_or(true), "parse_xml")?;
    let named = text.bytes().filter(|&b| b == b'<' || b == b'=').count();
    if named.saturating_mul(longest) > MAX_BYTES {
        return Err(too_large("parse_xml"));
    }
    drop(text);
    parse_xml(value, options)
}

fn join(call: &Call, ctx: &mut Context) -> Resolved {
    let array = call.get(ctx, "value")?;
    let separator = call.optional(ctx, "separator")?;
    let array = array.try_array()?;
    let items = array
        .iter()
        .map(Value::to_str_lossy)
        .collect::<Option<Vec<_>>>()
        .ok_or("all array items must be strings")?;
    let separator = match &separator {
        None => Cow::Borrowed(""),
        Some(value) => value.try_bytes_utf8_lossy()?,
    };
    let between = separator
        .len()
        .saturating_mul(items.len().saturating_sub(1));
    let length = items
        .iter()
        .map(|i| i.len())
        .fold(between, usize::saturating_add);
    if length > MAX_BYTES {
        return Err(too_large("join"));
    }
    Ok(items.join(&*separator).into())
}

/// The most bytes replacing `matches` matches of a `value` with `with` builds,
/// each `$` in `with` standing for at most the matched text.
fn replaced_length(value: &str, with: &str, matches: usize) -> usize {
    let dollars = if matches == 0 {
        0
    } else {
        with.matches('$').count()
    };
    let captured = value.len().saturating_mul(dollars);
    matches
        .saturating_mul(with.len())
        .saturating_add(captured)
        .saturating_add(value.len())
}

/// Whether replacing `pattern` in `value` stays within the bound. An argument of
/// the wrong type builds nothing.
fn replace_fits(value: &str, pattern: &Value, with: &str, limit: usize) -> bool {
    // Matches are counted only where the most there could be is past the bound.
    if replaced_length(value, with, (value.len() + 1).min(limit)) <= MAX_BYTES {
        return true;
    }
    let matches = match pattern {
        Value::Regex(regex) => regex.find_iter(value).count(),
        other => match other.to_str_lossy() {
            Some(pattern) => value.matches(&*pattern).count(),
            None => return true,
        },
    };
    replaced_length(value, with, matches.min(limit)) <= MAX_BYTES
}

fn replace(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    let pattern = call.get(ctx, "pattern")?;
    let with = call.get(ctx, "with")?;
    let count = call.optional(ctx, "count")?;
    let value = value.try_bytes_utf8_lossy()?;
    let with = with.try_bytes_utf8_lossy()?;
    let count = count.map_or(Ok(-1), Value::try_integer)?;
    // A count below 0 replaces every match, and 0 replaces none.
    let limit = usize::try_from(count).unwrap_or(usize::MAX);
    if !replace_fits(&value, &pattern, &with, limit) {
        return Err(too_large("replace"));
    }
    let replaced = match pattern {
        Value::Regex(regex) if limit > 0 => {
            // The regex crate takes a limit of 0 for every match.
            let every = usize::try_from(count).unwrap_or(0);
            regex.replacen(&value, every, with.as_ref()).into_owned()
        }
        Value::Regex(_) => value.into_owned(),
        other => match other.to_str_lossy() {
            Some(pattern) => value.replacen(&*pattern, &with, limit),
            None => {
                return Err(ValueError::Expected {
                    got: other.kind(),
                    expected: Kind::regex() | Kind::bytes(),
                }
                .into());
            }
        },
    };
    Ok(replaced.into())
}

/// The keys a call builds are charged here as it builds them.
fn spend(budget: &mut usize, bytes: usize, function: &str) -> Result<(), ExpressionError> {
    *budget = budget
        .checked_sub(bytes)
        .ok_or_else(|| too_large(function))?;
    Ok(())
}

/// `map`'s entries, each nested object outside `except` joined into its keys.
fn join_keys(
    map: ObjectMap,
    parent: Option<&str>,
    separator: &str,
    except: &[KeyString],
    budget: &mut usize,
    out: &mut ObjectMap,
) -> Result<(), ExpressionError> {
    for (key, value) in map {
        let kept = except.contains(&key);
        let key: KeyString = match parent {
            None => key,
            Some(parent) => {
                let length = parent.len() + separator.len() + key.len();
                spend(budget, length, "flatten")?;
                format!("{parent}{separator}{key}").into()
            }
        };
        match value {
            Value::Object(under) if !kept => {
                join_keys(under, Some(&key), separator, except, budget, out)?;
            }
            value => {
                out.insert(key, value);
            }
        }
    }
    Ok(())
}

fn join_arrays(array: Vec<Value>, out: &mut Vec<Value>) {
    for value in array {
        match value {
            Value::Array(under) => join_arrays(under, out),
            value => out.push(value),
        }
    }
}

fn flatten(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    let separator = call.optional(ctx, "separator")?;
    let separator = match &separator {
        None => Cow::Borrowed("."),
        Some(separator) => separator.try_bytes_utf8_lossy()?,
    };
    match value {
        Value::Array(array) => {
            let mut out = Vec::new();
            join_arrays(array, &mut out);
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = ObjectMap::new();
            let mut budget = MAX_BYTES;
            join_keys(map, None, &separator, &call.except, &mut budget, &mut out)?;
            Ok(Value::Object(out))
        }
        other => Err(ValueError::Expected {
            got: other.kind(),
            expected: Kind::array(Collection::any()) | Kind::object(Collection::any()),
        }
        .into()),
    }
}

/// Charge what an encoder builds for `value`: the joined key of every entry,
/// and `per_pair` delimiter bytes for every leaf.
fn charge_pairs(
    value: &Value,
    key_length: usize,
    per_pair: usize,
    budget: &mut usize,
    function: &str,
) -> Result<(), ExpressionError> {
    let under = |length: usize| key_length.saturating_add(length).saturating_add(1);
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                spend(budget, under(key.len()), function)?;
                charge_pairs(value, under(key.len()), per_pair, budget, function)?;
            }
        }
        Value::Array(array) => {
            for (i, value) in array.iter().enumerate() {
                let digits = i.checked_ilog10().unwrap_or(0) as usize + 1;
                spend(budget, under(digits), function)?;
                charge_pairs(value, under(digits), per_pair, budget, function)?;
            }
        }
        _ => spend(budget, per_pair, function)?,
    }
    Ok(())
}

/// The arguments of one encoder call besides its value.
struct Encoding {
    fields: Value,
    key_value: Value,
    field: Value,
    flatten_boolean: Value,
}

fn encode(value: Value, with: Encoding, function: &str) -> Resolved {
    let fields = with
        .fields
        .try_array()?
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            v.try_bytes_utf8_lossy()
                .map(|v| KeyString::from(v.into_owned()))
                .map_err(|e| format!("invalid field value type at index {i}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let object = value.try_object()?;
    let key_value = with.key_value.try_bytes_utf8_lossy()?;
    let field = with.field.try_bytes_utf8_lossy()?;
    let flatten_boolean = with.flatten_boolean.try_boolean()?;
    let per_pair = key_value.len().saturating_add(field.len());
    let mut budget = MAX_BYTES;
    for (key, value) in &object {
        spend(&mut budget, key.len(), function)?;
        charge_pairs(value, key.len(), per_pair, &mut budget, function)?;
    }
    encode_key_value::to_string(&object, &fields, &key_value, &field, flatten_boolean)
        .map(Value::from)
        .map_err(|e| format!("{function}: {e}").into())
}

fn key_value(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    let fields = call.optional(ctx, "fields_ordering")?;
    let key_value = call.optional(ctx, "key_value_delimiter")?;
    let field = call.optional(ctx, "field_delimiter")?;
    let flatten_boolean = call.optional(ctx, "flatten_boolean")?;
    let with = Encoding {
        fields: fields.unwrap_or_else(|| Value::Array(Vec::new())),
        key_value: key_value.unwrap_or_else(|| "=".into()),
        field: field.unwrap_or_else(|| " ".into()),
        flatten_boolean: flatten_boolean.unwrap_or(Value::Boolean(false)),
    };
    encode(value, with, "encode_key_value")
}

fn logfmt(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    let fields = call.optional(ctx, "fields_ordering")?;
    let with = Encoding {
        fields: fields.unwrap_or_else(|| Value::Array(Vec::new())),
        key_value: "=".into(),
        field: " ".into(),
        flatten_boolean: Value::Boolean(true),
    };
    encode(value, with, "encode_logfmt")
}

/// What a YAML mapping holds beyond its keys and values.
const MAPPING_BYTES: usize = 512;

/// Walks a YAML document as vrl's value would be built from it, aliases
/// expanded, and builds nothing.
struct Measure<'a> {
    budget: &'a mut usize,
    spent: &'a mut bool,
}

impl Measure<'_> {
    fn charge<E: serde::de::Error>(&mut self, bytes: usize) -> Result<(), E> {
        let cost = bytes.saturating_add(size_of::<Value>());
        let Some(left) = self.budget.checked_sub(cost) else {
            *self.spent = true;
            return Err(E::custom("too large"));
        };
        *self.budget = left;
        Ok(())
    }

    const fn under(&mut self) -> Measure<'_> {
        Measure {
            budget: self.budget,
            spent: self.spent,
        }
    }
}

impl<'de> DeserializeSeed<'de> for Measure<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Measure<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any valid YAML value")
    }

    fn visit_bool<E: serde::de::Error>(mut self, _: bool) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_i64<E: serde::de::Error>(mut self, _: i64) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_i128<E: serde::de::Error>(mut self, _: i128) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_u64<E: serde::de::Error>(mut self, _: u64) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_u128<E: serde::de::Error>(mut self, _: u128) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_f64<E: serde::de::Error>(mut self, _: f64) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_str<E: serde::de::Error>(mut self, v: &str) -> Result<(), E> {
        self.charge(v.len())
    }

    fn visit_unit<E: serde::de::Error>(mut self) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_none<E: serde::de::Error>(mut self) -> Result<(), E> {
        self.charge(0)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
        self.charge(0)?;
        while seq.next_element_seed(self.under())?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<(), A::Error> {
        self.charge(MAPPING_BYTES)?;
        while map.next_key_seed(Key(self.under()))?.is_some() {
            map.next_value_seed(self.under())?;
        }
        Ok(())
    }
}

/// A mapping key, which vrl keeps as its text whatever it looks like.
struct Key<'a>(Measure<'a>);

impl<'de> DeserializeSeed<'de> for Key<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for Key<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: serde::de::Error>(mut self, v: &str) -> Result<(), E> {
        self.0.charge(v.len())
    }
}

fn unreadable(e: &serde_yaml_ng::Error) -> ExpressionError {
    format!("unable to parse yaml: {e}").into()
}

fn yaml(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    values::within(&value, call.limit, call.name)?;
    let bytes = value.try_bytes()?;
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    // A document with no `*` holds no alias, so it needs no measuring.
    if text.contains(&b'*') {
        let (mut budget, mut spent) = (MAX_BYTES, false);
        let measure = Measure {
            budget: &mut budget,
            spent: &mut spent,
        };
        // An unreadable document stops this pass no later than vrl's, which reports it.
        let _ = measure.deserialize(serde_yaml_ng::Deserializer::from_slice(text));
        if spent {
            return Err(too_large("parse_yaml"));
        }
    }
    serde_yaml_ng::from_slice::<Value>(text).map_err(|e| unreadable(&e))
}

fn sieve(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    let permitted = call.get(ctx, "permitted_characters")?;
    let single = call.optional(ctx, "replace_single")?;
    let repeated = call.optional(ctx, "replace_repeated")?;
    let value = value.try_bytes_utf8_lossy()?;
    let single = match &single {
        None => Cow::Borrowed(""),
        Some(single) => single.try_bytes_utf8_lossy()?,
    };
    let repeated = match &repeated {
        None => Cow::Borrowed(""),
        Some(repeated) => repeated.try_bytes_utf8_lossy()?,
    };
    let regex = match permitted {
        Value::Regex(regex) => regex,
        other => {
            return Err(ValueError::Expected {
                got: other.kind(),
                expected: Kind::regex(),
            }
            .into());
        }
    };
    let mut result = String::with_capacity(value.len());
    let mut last_end = 0;
    for found in regex.find_iter(&value) {
        let gap = match found.start() - last_end {
            0 => "",
            1 => &*single,
            _ => &*repeated,
        };
        if result.len() + gap.len() + found.len() > MAX_BYTES {
            return Err(too_large("sieve"));
        }
        result += gap;
        result += found.as_str();
        last_end = found.end();
    }
    Ok(result.into())
}

/// About the bytes `value` holds in memory.
fn size(value: &Value) -> usize {
    let held = match value {
        Value::Object(map) => map.iter().map(|(k, v)| k.len() + size(v)).sum(),
        Value::Array(array) => array.iter().map(size).sum(),
        other => other.to_str_lossy().map_or(0, |s| s.len()),
    };
    held + size_of::<Value>()
}

/// One copy of `root` for each element of the array at `path`, holding that
/// element there.
fn copies(root: &Value, path: &OwnedValuePath) -> Resolved {
    let mut rest = root.clone();
    let elements = rest
        .remove(path, true)
        .ok_or(ValueError::Expected {
            got: Kind::null(),
            expected: Kind::array(Collection::any()),
        })?
        .try_array()?;
    let built = size(&rest)
        .saturating_mul(elements.len())
        .saturating_add(elements.iter().map(size).sum());
    if built > MAX_BYTES {
        return Err(too_large("unnest"));
    }
    Ok(Value::Array(
        elements
            .into_iter()
            .map(|element| {
                let mut event = rest.clone();
                event.insert(path, element);
                event
            })
            .collect(),
    ))
}

fn unnest(call: &Call, ctx: &mut Context) -> Resolved {
    let Some(query) = &call.query else {
        return call.upstream.resolve(ctx);
    };
    let path = query.path();
    match query.target() {
        QueryTarget::External(prefix) => {
            let root = OwnedTargetPath::root(*prefix);
            match ctx.target().target_get(&root) {
                Ok(Some(value)) => copies(value, path),
                _ => call.upstream.resolve(ctx),
            }
        }
        QueryTarget::Internal(variable) => {
            let value = ctx
                .state()
                .variable(variable.ident())
                .unwrap_or(&Value::Null);
            copies(value, path)
        }
        QueryTarget::Container(container) => copies(&container.resolve(ctx)?, path),
        QueryTarget::FunctionCall(function) => copies(&function.resolve(ctx)?, path),
    }
}

fn format_number(call: &Call, ctx: &mut Context) -> Resolved {
    let value = call.get(ctx, "value")?;
    let scale = call.optional(ctx, "scale")?;
    let grouping = call.optional(ctx, "grouping_separator")?;
    let decimal = call.optional(ctx, "decimal_separator")?;
    let number: Decimal = match value {
        Value::Integer(v) => v.into(),
        Value::Float(v) => Decimal::from_f64(*v).ok_or("format_number: the number is too large")?,
        other => {
            return Err(ValueError::Expected {
                got: other.kind(),
                expected: Kind::integer() | Kind::float(),
            }
            .into());
        }
    };
    let scale = scale.map(Value::try_integer).transpose()?;
    let grouping = grouping.map(Value::try_bytes).transpose()?;
    let decimal = decimal.map_or_else(|| Ok(".".into()), Value::try_bytes)?;

    let text = number.to_string();
    let (whole, fraction) = text
        .split_once('.')
        .map_or((text.as_str(), None), |(w, f)| (w, Some(f.to_owned())));
    // A negative scale is past the bound.
    let scale = scale.map(|s| usize::try_from(s).unwrap_or(usize::MAX));
    let fraction = match scale {
        Some(0) => None,
        Some(places) => {
            if places > MAX_BYTES {
                return Err(too_large("format_number"));
            }
            let mut fraction = fraction.unwrap_or_default();
            fraction.truncate(places);
            let zeros = places - fraction.len();
            fraction.extend(std::iter::repeat_n('0', zeros));
            Some(fraction)
        }
        None => fraction,
    };

    let mut whole = whole.to_owned();
    if let Some(separator) = grouping {
        let separator = String::from_utf8_lossy(&separator);
        // The stdlib's grouping: a sign counts as a digit, and a length that is
        // a multiple of three gets a leading separator.
        let start = whole.len() % 3;
        let after_start = whole.len().saturating_sub(start);
        if separator.len().saturating_mul(after_start / 3 + 1) > MAX_BYTES {
            return Err(too_large("format_number"));
        }
        for (i, position) in (0..after_start).step_by(3).enumerate() {
            whole.insert_str(position + i * separator.len() + start, &separator);
        }
    }
    let Some(fraction) = fraction else {
        return Ok(whole.into());
    };
    if decimal.len() > MAX_BYTES - fraction.len() {
        return Err(too_large("format_number"));
    }
    Ok(format!("{whole}{}{fraction}", String::from_utf8_lossy(&decimal)).into())
}

#[cfg(test)]
#[path = "bounded_tests.rs"]
mod tests;
