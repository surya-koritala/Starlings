//! Every key of the configuration file, read off the configuration structs
//! themselves: their `Deserialize` implementations are asked what they
//! accept, so a key added to a struct is listed without a second table.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde::de::{self, DeserializeSeed, Deserializer, IntoDeserializer, Visitor};
use serde::Deserialize;
use serde_json::Value;

/// One configuration key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Dotted path, as `starlings config get` takes it. `<name>` stands for
    /// a name the user chooses and `[]` for a list entry.
    pub path: String,
    /// What the value is: `boolean`, `integer`, `string`, `list of ...`.
    pub kind: String,
    /// The key may be left out with no value standing in for it.
    pub optional: bool,
    /// The default, as JSON; `None` when the key is unset by default.
    pub default: Option<Value>,
}

#[derive(Default)]
struct State {
    found: BTreeMap<String, (String, bool)>,
    skip: BTreeSet<String>,
    failed: Option<String>,
}

#[derive(Debug)]
struct Stop(String);

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Stop {}

impl de::Error for Stop {
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

struct Probe<'a> {
    path: String,
    optional: bool,
    state: &'a RefCell<State>,
}

fn join(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}.{name}")
    }
}

impl<'a> Probe<'a> {
    fn child(&self, path: String) -> Probe<'a> {
        Probe {
            path,
            optional: false,
            state: self.state,
        }
    }

    fn record(&self, kind: &str) {
        self.state
            .borrow_mut()
            .found
            .entry(self.path.clone())
            .or_insert_with(|| (kind.to_string(), self.optional));
    }

    /// Replace what probing `child` recorded for a scalar by `prefix` + its
    /// kind on this path; a table keeps its own keys.
    fn collapse(&self, child: &str, prefix: &str) {
        let mut state = self.state.borrow_mut();
        let kind = match state.found.remove(child) {
            Some((kind, _)) => format!("{prefix} of {kind}"),
            None => format!("{prefix} of tables"),
        };
        let optional = self.optional;
        state
            .found
            .entry(self.path.clone())
            .or_insert((kind, optional));
    }

    fn fail(&self, child: &str) {
        let mut state = self.state.borrow_mut();
        if state.failed.is_none() {
            state.failed = Some(child.to_string());
        }
    }

    fn skipped(&self, path: &str) -> bool {
        self.state.borrow().skip.contains(path)
    }
}

struct Fields<'a, 'p> {
    probe: &'p Probe<'a>,
    names: std::slice::Iter<'static, &'static str>,
    current: String,
}

impl<'de, 'a, 'p> de::MapAccess<'de> for Fields<'a, 'p> {
    type Error = Stop;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Stop> {
        for name in self.names.by_ref() {
            let path = join(&self.probe.path, name);
            if self.probe.skipped(&path) {
                self.probe.child(path).record("value");
                continue;
            }
            self.current = path;
            return seed.deserialize((*name).into_deserializer()).map(Some);
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Stop> {
        let path = std::mem::take(&mut self.current);
        seed.deserialize(self.probe.child(path.clone()))
            .inspect_err(|_| self.probe.fail(&path))
    }
}

struct Entries<'a, 'p> {
    probe: &'p Probe<'a>,
    left: usize,
    path: String,
    /// A list entry that cannot be probed ends the list instead of failing.
    lenient: bool,
}

impl<'de, 'a, 'p> de::SeqAccess<'de> for Entries<'a, 'p> {
    type Error = Stop;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Stop> {
        if self.left == 0 || self.probe.skipped(&self.path) {
            return Ok(None);
        }
        self.left -= 1;
        match seed.deserialize(self.probe.child(self.path.clone())) {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                self.probe.fail(&self.path);
                if self.lenient {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }
    }
}

impl<'de, 'a, 'p> de::MapAccess<'de> for Entries<'a, 'p> {
    type Error = Stop;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Stop> {
        if self.left == 0 || self.probe.skipped(&self.path) {
            return Ok(None);
        }
        self.left -= 1;
        seed.deserialize("name".into_deserializer())
            .map(Some)
            .inspect_err(|_| self.probe.fail(&self.path))
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Stop> {
        seed.deserialize(self.probe.child(self.path.clone()))
            .inspect_err(|_| self.probe.fail(&self.path))
    }
}

struct Variant<'a> {
    probe: Probe<'a>,
    name: &'static str,
}

impl<'de, 'a> de::EnumAccess<'de> for Variant<'a> {
    type Error = Stop;
    type Variant = Probe<'a>;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Probe<'a>), Stop> {
        Ok((seed.deserialize(self.name.into_deserializer())?, self.probe))
    }
}

impl<'de, 'a> de::VariantAccess<'de> for Probe<'a> {
    type Error = Stop;

    fn unit_variant(self) -> Result<(), Stop> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Stop> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Stop> {
        self.deserialize_tuple(len, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Stop> {
        self.deserialize_struct("", fields, visitor)
    }
}

macro_rules! scalar {
    ($($method:ident => $kind:literal, $visit:ident($value:expr);)*) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
            self.record($kind);
            visitor.$visit($value)
        })*
    };
}

impl<'de, 'a> Deserializer<'de> for Probe<'a> {
    type Error = Stop;

    scalar! {
        deserialize_bool => "boolean", visit_bool(false);
        deserialize_i8 => "integer", visit_i8(0);
        deserialize_i16 => "integer", visit_i16(0);
        deserialize_i32 => "integer", visit_i32(0);
        deserialize_i64 => "integer", visit_i64(0);
        deserialize_i128 => "integer", visit_i128(0);
        deserialize_u8 => "integer", visit_u8(0);
        deserialize_u16 => "integer", visit_u16(0);
        deserialize_u32 => "integer", visit_u32(0);
        deserialize_u64 => "integer", visit_u64(0);
        deserialize_u128 => "integer", visit_u128(0);
        deserialize_f32 => "number", visit_f32(0.0);
        deserialize_f64 => "number", visit_f64(0.0);
        deserialize_char => "string", visit_char('a');
        deserialize_str => "string", visit_str("");
        deserialize_string => "string", visit_string(String::new());
        deserialize_bytes => "bytes", visit_bytes(&[]);
        deserialize_byte_buf => "bytes", visit_byte_buf(Vec::new());
    }

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Stop> {
        self.record("value");
        Err(Stop("a value of any type".into()))
    }

    fn deserialize_option<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Stop> {
        self.optional = true;
        visitor.visit_some(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Stop> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Stop> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
        let path = format!("{}[]", self.path);
        let value = visitor.visit_seq(Entries {
            probe: &self,
            left: 1,
            path: path.clone(),
            lenient: true,
        });
        self.collapse(&path, "list");
        value
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Stop> {
        let path = format!("{}[]", self.path);
        let value = visitor.visit_seq(Entries {
            probe: &self,
            left: len,
            path: path.clone(),
            lenient: false,
        });
        self.collapse(&path, "list");
        value
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Stop> {
        self.deserialize_tuple(len, visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
        let path = join(&self.path, "<name>");
        let value = visitor.visit_map(Entries {
            probe: &self,
            left: 1,
            path: path.clone(),
            lenient: false,
        });
        self.collapse(&path, "table");
        value
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Stop> {
        visitor.visit_map(Fields {
            probe: &self,
            names: fields.iter(),
            current: String::new(),
        })
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Stop> {
        self.record(&format!("one of {}", variants.join(", ")));
        let Some(name) = variants.first() else {
            return Err(Stop("an enum without variants".into()));
        };
        visitor.visit_enum(Variant { probe: self, name })
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Stop> {
        Err(Stop("an identifier".into()))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
        visitor.visit_unit()
    }
}

/// Dotted path -> value of every leaf of `value`. An empty table or a list
/// is a leaf.
pub fn flatten(value: &Value) -> BTreeMap<String, Value> {
    fn walk(path: String, value: &Value, out: &mut BTreeMap<String, Value>) {
        match value {
            Value::Object(map) if !map.is_empty() => {
                for (name, child) in map {
                    walk(join(&path, &quote_segment(name)), child, out);
                }
            }
            other if !path.is_empty() => {
                out.insert(path, other.clone());
            }
            _ => {}
        }
    }
    let mut out = BTreeMap::new();
    walk(String::new(), value, &mut out);
    out
}

/// A path segment, quoted when it is not a bare TOML key.
pub fn quote_segment(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        name.to_string()
    } else {
        format!("{name:?}")
    }
}

/// Every key `T` accepts, with the defaults `defaults` (a serialized `T`)
/// carries.
pub fn keys_of<T: for<'de> Deserialize<'de>>(defaults: &Value) -> Vec<Key> {
    let state = RefCell::new(State::default());
    // Each pass stops at the first value the probe cannot stand in for;
    // that key is then left to its default and the pass repeated.
    for _ in 0..10_000 {
        {
            let mut state = state.borrow_mut();
            state.failed = None;
        }
        let _ = T::deserialize(Probe {
            path: String::new(),
            optional: false,
            state: &state,
        });
        let mut state = state.borrow_mut();
        match state.failed.take() {
            Some(path) if state.skip.insert(path.clone()) => {}
            _ => break,
        }
    }
    let state = state.into_inner();
    let mut defaults = flatten(defaults);
    let mut keys: Vec<Key> = state
        .found
        .into_iter()
        .map(|(path, (kind, optional))| Key {
            default: defaults.remove(&path).filter(|value| !value.is_null()),
            path,
            kind,
            optional,
        })
        .collect();
    // Defaults below a table of chosen names (`[api_keys]`) or of any type.
    for (path, value) in defaults {
        let covered = keys.iter().any(|key| {
            path.strip_prefix(&key.path)
                .is_some_and(|rest| rest.starts_with('.'))
                || key.path.contains("<name>")
        });
        if !covered && !value.is_null() {
            keys.push(Key {
                path,
                kind: "value".into(),
                optional: false,
                default: Some(value),
            });
        }
    }
    keys.sort_by(|left, right| left.path.cmp(&right.path));
    keys
}

/// Every key of the configuration file with its default.
pub fn keys() -> Vec<Key> {
    let defaults = serde_json::to_value(kernel::config::Config::default()).unwrap_or(Value::Null);
    keys_of::<kernel::config::Config>(&defaults)
}

/// The nearest of `candidates` to `word`, when one is near enough to be a
/// likely misspelling.
pub fn nearest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    fn distance(left: &str, right: &str) -> usize {
        let (left, right): (Vec<char>, Vec<char>) =
            (left.chars().collect(), right.chars().collect());
        let mut row: Vec<usize> = (0..=right.len()).collect();
        for (i, l) in left.iter().enumerate() {
            let mut previous = row[0];
            row[0] = i + 1;
            for (j, r) in right.iter().enumerate() {
                let current = row[j + 1];
                row[j + 1] = (previous + usize::from(l != r))
                    .min(row[j] + 1)
                    .min(current + 1);
                previous = current;
            }
        }
        row[right.len()]
    }
    candidates
        .into_iter()
        .map(|candidate| (distance(word, candidate), candidate))
        .filter(|(distance, candidate)| {
            *distance
                <= if candidate.len().max(word.len()) >= 8 {
                    2
                } else {
                    1
                }
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, serde::Serialize, Deserialize)]
    #[serde(default)]
    struct Inner {
        level: Option<Level>,
        names: Vec<String>,
        limits: std::collections::HashMap<String, u32>,
        rules: Vec<Rule>,
    }

    #[derive(Default, serde::Serialize, Deserialize)]
    struct Rule {
        subject: String,
        port: wrapper::NonZeroU16Wrapper,
    }

    #[derive(serde::Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Level {
        Low,
        High,
    }

    #[derive(serde::Serialize, Deserialize)]
    #[serde(default)]
    struct Outer {
        enabled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        hidden: Option<String>,
        inner: Inner,
        anything: serde_json::Value,
        after: u64,
    }

    impl Default for Outer {
        fn default() -> Self {
            Self {
                enabled: true,
                hidden: None,
                inner: Inner::default(),
                anything: Value::Null,
                after: 7,
            }
        }
    }

    mod wrapper {
        /// A value the probe's zero cannot stand in for.
        #[derive(serde::Serialize, serde::Deserialize)]
        #[serde(try_from = "u16")]
        pub struct NonZeroU16Wrapper(u16);
        impl Default for NonZeroU16Wrapper {
            fn default() -> Self {
                Self(1)
            }
        }
        impl TryFrom<u16> for NonZeroU16Wrapper {
            type Error = String;
            fn try_from(value: u16) -> Result<Self, String> {
                (value != 0).then_some(Self(value)).ok_or("zero".into())
            }
        }
    }

    #[test]
    fn every_field_is_found_with_its_kind_and_default() {
        let keys = keys_of::<Outer>(&serde_json::to_value(Outer::default()).unwrap());
        let line = |path: &str| {
            let key = keys
                .iter()
                .find(|key| key.path == path)
                .unwrap_or_else(|| panic!("{path} is missing from {keys:?}"));
            (key.kind.clone(), key.optional, key.default.clone())
        };
        assert_eq!(
            line("enabled"),
            ("boolean".into(), false, Some(true.into()))
        );
        // Left out of the serialized defaults, found all the same.
        assert_eq!(line("hidden"), ("string".into(), true, None));
        assert_eq!(line("inner.level"), ("one of low, high".into(), true, None));
        assert_eq!(line("inner.names").0, "list of string");
        assert_eq!(line("inner.limits").0, "table of integer");
        assert_eq!(line("inner.rules[].subject").0, "string");
        // A value that cannot be probed keeps its key and its siblings.
        assert_eq!(line("inner.rules[].port").0, "integer");
        assert_eq!(line("anything").0, "value");
        assert_eq!(line("after"), ("integer".into(), false, Some(7.into())));
    }

    #[test]
    fn the_configuration_lists_keys_of_every_table() {
        let keys = keys();
        for path in [
            "llm_provider",
            "provider.base_url",
            "budgets.max_steps",
            "display.interface",
            "sessions.retention_days",
            "run.toolsets",
            "timezone",
            "web_search.provider",
            "mcp.servers[].name",
        ] {
            assert!(keys.iter().any(|key| key.path == path), "{path} is missing");
        }
    }

    #[test]
    fn a_misspelling_finds_its_neighbour() {
        let known = ["sessions", "setup", "status", "config"];
        assert_eq!(nearest("sesions", known), Some("sessions"));
        assert_eq!(nearest("confg", known), Some("config"));
        assert_eq!(nearest("gateway", known), None);
    }
}
