//! Check only the paths that identify comparable windows. Serde's Value
//! keeps the last repeated key, which is insufficient evidence for grouping.

use serde::{
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};

#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Field {
    #[serde(alias = "rateLimit")]
    RateLimit,
    #[serde(alias = "primaryWindow")]
    PrimaryWindow,
    #[serde(alias = "secondaryWindow")]
    SecondaryWindow,
    #[serde(alias = "limitWindowSeconds")]
    LimitWindowSeconds,
    Limits,
    Kind,
    Scope,
    Model,
    DisplayName,
    #[serde(other)]
    Other,
}

pub(super) fn unique(body: &str) -> bool {
    serde_json::from_str::<Selectors>(body).is_ok()
}

struct Selectors;

impl<'de> Deserialize<'de> for Selectors {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(Selectors)
    }
}

impl<'de> Visitor<'de> for Selectors {
    type Value = Self;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unique quota selectors")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self, M::Error> {
        let mut seen = std::collections::HashSet::new();
        while let Some(field) = map.next_key::<Field>()? {
            if field == Field::Other {
                map.next_value::<IgnoredAny>()?;
                continue;
            }
            if !seen.insert(field) {
                return Err(serde::de::Error::custom("ambiguous quota selector"));
            }
            map.next_value::<Self>()?;
        }
        Ok(self)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self, S::Error> {
        while seq.next_element::<Self>()?.is_some() {}
        Ok(self)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
}
