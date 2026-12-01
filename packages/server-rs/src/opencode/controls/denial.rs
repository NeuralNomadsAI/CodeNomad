//! A Rune denial admits the native request identity without consuming its patch.
use serde::{
    Deserializer,
    de::{DeserializeSeed, Error, IgnoredAny, MapAccess, Visitor},
};
use serde_json::{Map, Value};
use std::{cell::RefCell, fmt, io::Read};

struct Receipt<'a> {
    prefix: &'a RefCell<Option<Map<String, Value>>>,
    in_data: bool,
}

impl<'de> DeserializeSeed<'de> for Receipt<'_> {
    type Value = Map<String, Value>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Receipt<'_> {
    type Value = Map<String, Value>;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("pending permission object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        if !self.in_data {
            let mut row = None;
            while let Some(key) = map.next_key::<String>()? {
                if key == "data" && row.is_none() {
                    row = Some(map.next_value_seed(Receipt { in_data: true, ..self })?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            return row.ok_or_else(|| A::Error::custom("missing permission data"));
        }
        let mut row = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "id" | "sessionID" | "action" | "message" | "resources" | "source" => {
                    if row.contains_key(&key) {
                        return Err(A::Error::custom("duplicate permission field"));
                    }
                    let value = map.next_value::<Value>()?;
                    row.insert(key, value);
                }
                "metadata" if row.contains_key("id") && row.contains_key("sessionID") => {
                    // The authenticated native point response already supplied the identity.
                    // Leaving its body here keeps denial independent of the patch transfer.
                    self.prefix.replace(Some(row));
                    return Err(A::Error::custom("permission identity read"));
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(row)
    }
}

pub(super) fn decode(reader: impl Read) -> serde_json::Result<Value> {
    let prefix = RefCell::new(None);
    let mut json = serde_json::Deserializer::from_reader(reader);
    let result = (Receipt { prefix: &prefix, in_data: false }).deserialize(&mut json);
    if let Some(row) = prefix.into_inner() {
        return Ok(Value::Object(row));
    }
    let row = result?;
    json.end()?;
    Ok(Value::Object(row))
}

#[test]
fn denial_needs_the_identity_before_it_can_stop_reading_a_patch() {
    let parts = br#"{"data":{"id":"p","sessionID":"s","action":"edit","resources":["a"],"metadata":"#;
    let row = decode(parts.as_slice()).unwrap();
    assert_eq!(row["id"], "p");
    assert_eq!(row["sessionID"], "s");
    assert_eq!(row["resources"], serde_json::json!(["a"]));
    let no_identity = br#"{"data":{"metadata":"#;
    assert!(decode(no_identity.as_slice()).is_err());
}
