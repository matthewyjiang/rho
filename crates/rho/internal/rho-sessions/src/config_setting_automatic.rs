//! The setting type of a percent rho chooses until someone sets one.

use rho_protocol::{SettingKind, SettingValue};

use super::{integer_in, integer_kind, integer_value, read_integer, IntegerSpec, SettingType};
use crate::config::document::ConfigDocument;

/// A percent someone may set. Two are equal when the file holds the same,
/// whatever applies while it holds none.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AutomaticPercent {
    /// The number the file sets.
    pub(crate) own: Option<u8>,
    /// The number that applies; `None` while that differs between models.
    pub(crate) in_use: Option<u8>,
}

impl PartialEq for AutomaticPercent {
    fn eq(&self, other: &Self) -> bool {
        self.own == other.own
    }
}

impl AutomaticPercent {
    fn own(number: u64) -> Result<Self, String> {
        let own = u8::try_from(number).map_err(|_| "must be at most 100".to_owned())?;
        Ok(Self {
            own: Some(own),
            in_use: Some(own),
        })
    }
}

impl SettingType for AutomaticPercent {
    type Spec = IntegerSpec;
    const AUTOMATIC: bool = true;
    fn kind(spec: &IntegerSpec) -> SettingKind {
        integer_kind(spec)
    }
    fn read(doc: &ConfigDocument, key: &str, spec: &IntegerSpec) -> Result<Option<Self>, String> {
        read_integer(doc, key, spec)?.map(Self::own).transpose()
    }
    fn write(&self, doc: &mut ConfigDocument, key: &str) {
        match self.own {
            Some(percent) => doc.set_value(key, integer_value(percent.into())),
            None => doc.remove(key),
        }
    }
    fn to_wire(&self) -> Option<SettingValue> {
        self.in_use
            .map(|percent| SettingValue::Integer(percent.into()))
    }
    fn from_wire(value: &SettingValue, spec: &IntegerSpec, _: &Self) -> Result<Self, String> {
        Self::own(integer_in(value, spec)?)
    }
}
