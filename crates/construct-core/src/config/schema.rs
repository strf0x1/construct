//! Every key path `Config` deserializes, found by driving its `Deserialize`
//! impl with a deserializer that answers every question with a stand-in
//! value and records the field names serde asks for. A user-named table
//! (`BTreeMap<String, _>`) shows as `*`, an array element as `[]`.
//!
//! The design choice: the schema is read from the derive itself, so a field
//! added to any config struct shows up here without anyone listing it.

use super::doc_table;
use serde::de::value::Error;
use serde::de::{DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// One path's declaring struct field, when the path is a field rather than a
/// map or list expansion (`*` or `[]`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Node {
    pub(crate) field: Option<(String, String)>,
}

type Seen = Rc<RefCell<BTreeMap<String, Node>>>;

/// Every path of `T` and its declaring field, plus whether the walk finished:
/// a stand-in value some type refuses stops the walk there.
pub(crate) fn nodes<'de, T: serde::Deserialize<'de>>() -> (BTreeMap<String, Node>, Result<(), String>) {
    let seen: Seen = Rc::default();
    let done = T::deserialize(Tracer { path: String::new(), seen: seen.clone() }).map(drop).map_err(|e| e.to_string());
    let out = seen.borrow().clone();
    (out, done)
}

/// Every path of `T`, for the class table's walk.
#[cfg(test)]
pub(crate) fn paths<'de, T: serde::Deserialize<'de>>() -> (std::collections::BTreeSet<String>, Result<(), String>) {
    let (nodes, done) = nodes::<T>();
    (nodes.into_keys().collect(), done)
}

/// The default value for a schema field path, generated from the owning
/// struct's `Default`.
pub(crate) fn default_value(path: &str) -> Option<serde_json::Value> {
    doc_table::default_value(path)
}

/// The doc and declared type for `path`: its own field's, or the field that
/// owns a map/list expansion. An undocumented field has no doc.
pub(crate) fn resolve(nodes: &BTreeMap<String, Node>, path: &str) -> Option<(&'static str, &'static str)> {
    let mut current = path;
    loop {
        let node = nodes.get(current)?;
        if let Some((owner, field)) = &node.field {
            let found = doc_table::FIELDS.iter().find(|&&(o, f, _, _)| o == owner && f == field)?;
            let (ty, doc) = (found.2, found.3);
            return (!doc.is_empty()).then_some((ty, doc));
        }
        current = current.rsplit_once('.')?.0;
    }
}

struct Tracer {
    path: String,
    seen: Seen,
}

impl Tracer {
    fn child(&self, key: &str, field: Option<(String, String)>) -> Tracer {
        let path = if self.path.is_empty() { key.to_string() } else { format!("{}.{key}", self.path) };
        self.seen.borrow_mut().insert(path.clone(), Node { field });
        Tracer { path, seen: self.seen.clone() }
    }
}

/// A table's fields, each value traced under its own key.
struct Fields {
    parent: Tracer,
    /// The struct whose fields these are; `None` for a map's `*` entry.
    owner: Option<&'static str>,
    keys: Vec<String>,
    next: usize,
}

impl<'de> MapAccess<'de> for Fields {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Error> {
        let Some(key) = self.keys.get(self.next) else { return Ok(None) };
        seed.deserialize(key.clone().into_deserializer()).map(Some)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let key = self.keys.get(self.next).cloned().unwrap_or_default();
        self.next += 1;
        let field = self.owner.map(|owner| (owner.to_string(), key.clone()));
        seed.deserialize(self.parent.child(&key, field))
    }
}

/// One element, traced under `[]`.
struct One(Option<Tracer>);

impl<'de> SeqAccess<'de> for One {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Error> {
        match self.0.take() {
            Some(t) => seed.deserialize(t.child("[]", None)).map(Some),
            None => Ok(None),
        }
    }
}

macro_rules! stand_in {
    ($($method:ident => $visit:ident($($value:expr)?)),* $(,)?) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            visitor.$visit($($value)?)
        })*
    };
}

impl<'de> Deserializer<'de> for Tracer {
    type Error = Error;

    stand_in! {
        // A type that asks for "anything" (`untagged`, a custom impl) is a
        // leaf to the schema, spelled as a string.
        deserialize_any => visit_str(""),
        deserialize_str => visit_str(""),
        deserialize_string => visit_str(""),
        deserialize_identifier => visit_str(""),
        deserialize_char => visit_char('a'),
        deserialize_bool => visit_bool(false),
        deserialize_i8 => visit_i64(0),
        deserialize_i16 => visit_i64(0),
        deserialize_i32 => visit_i64(0),
        deserialize_i64 => visit_i64(0),
        deserialize_u8 => visit_u64(0),
        deserialize_u16 => visit_u64(0),
        deserialize_u32 => visit_u64(0),
        deserialize_u64 => visit_u64(0),
        deserialize_f32 => visit_f64(0.0),
        deserialize_f64 => visit_f64(0.0),
        deserialize_unit => visit_unit(),
        deserialize_ignored_any => visit_unit(),
        deserialize_bytes => visit_bytes(&[]),
        deserialize_byte_buf => visit_bytes(&[]),
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_some(self)
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_seq(One(Some(self)))
    }
    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_seq(One(Some(self)))
    }
    fn deserialize_tuple_struct<V: Visitor<'de>>(self, _: &'static str, _: usize, v: V) -> Result<V::Value, Error> {
        v.visit_seq(One(Some(self)))
    }
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_map(Fields { parent: self, owner: None, keys: vec!["*".into()], next: 0 })
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        for field in fields {
            let _ = self.child(field, Some((name.to_string(), (*field).to_string())));
        }
        visitor.visit_map(Fields {
            parent: self,
            owner: Some(name),
            keys: fields.iter().map(|f| f.to_string()).collect(),
            next: 0,
        })
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let first = variants.first().copied().unwrap_or_default();
        visitor.visit_enum(first.into_deserializer())
    }
}
