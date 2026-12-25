//! One completed tool result, with independent model and script views.

#[cfg(test)]
#[path = "rendered_tests.rs"]
mod tests;

use crate::long_text::LongText;
use rho_sdk::tool::{ToolAsset, ToolError, ToolErrorKind, ToolMetadata, ToolOutput};
use schemars::{generate::SchemaSettings, JsonSchema};
use serde::Serialize;
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, LazyLock, OnceLock, RwLock},
};

/// Measure serialized JSON bytes without allocating an encoded copy.
pub fn json_len<T: Serialize + ?Sized>(value: &T) -> Result<usize, serde_json::Error> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value)?;
    Ok(counter.0)
}

/// How the note about dropped data starts.
const DROPPED_DATA: &str = "[structured data truncated: ";

/// Says that a result's data was too large, for scripts, which read it. The
/// model reads the line too: a tool can't tell who calls.
fn dropped_data_note(max_output_bytes: usize, asked: usize) -> String {
    format!("{DROPPED_DATA}max_output_bytes {max_output_bytes}, received {asked} bytes]\n")
}

/// `text` without the note [`Rendered::limit_data`] put in front.
pub(crate) fn without_dropped_data_note(text: &str) -> &str {
    match text.split_once('\n') {
        Some((note, rest)) if note.starts_with(DROPPED_DATA) => rest,
        _ => text,
    }
}

/// The most text a result with `data` has room for, so that
/// [`Rendered::limit_data`] won't cut it.
pub(crate) fn text_room<T: Serialize>(
    max_output_bytes: usize,
    data: &T,
) -> Result<usize, serde_json::Error> {
    let asked = json_len(data)?;
    Ok(if asked > max_output_bytes {
        max_output_bytes.saturating_sub(dropped_data_note(max_output_bytes, asked).len())
    } else {
        max_output_bytes
    })
}

/// A completed result. Missing data means the tool has no script-facing value.
/// Structured data is bounded by its serialized JSON bytes via [`Self::limit_data`];
/// oversized data is omitted with an explicit truncation notice. Assets are
/// independent of the text and structured budgets.
#[derive(Debug, PartialEq)]
pub struct Rendered<T> {
    text: String,
    data: Option<T>,
    failed: bool,
    assets: Vec<ToolAsset>,
}

impl<T> Rendered<T> {
    pub fn new(text: String, data: T) -> Self {
        Self {
            text,
            data: Some(data),
            failed: false,
            assets: Vec::new(),
        }
    }

    pub fn text_only(text: String) -> Self {
        Self {
            text,
            data: None,
            failed: false,
            assets: Vec::new(),
        }
    }

    pub fn failed_if(mut self, failed: bool) -> Self {
        self.failed = failed;
        self
    }

    pub fn with_assets(mut self, assets: Vec<ToolAsset>) -> Self {
        self.assets = assets;
        self
    }

    pub fn map_text(mut self, map: impl FnOnce(String) -> String) -> Self {
        self.text = map(self.text);
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn data(&self) -> Option<&T> {
        self.data.as_ref()
    }
    pub fn is_failure(&self) -> bool {
        self.failed
    }
    pub fn assets(&self) -> &[ToolAsset] {
        &self.assets
    }

    /// Legacy model-only callers do not serialize the typed script view.
    pub fn into_result(self, id: String) -> crate::tool::ToolResult {
        let status = if self.failed {
            rho_sdk::model::ToolResultStatus::Failed
        } else {
            rho_sdk::model::ToolResultStatus::Succeeded
        };
        crate::tool::ToolResult::new(id, status, self.text)
    }
}

impl<T: Serialize> Rendered<T> {
    /// Omit oversized structured data instead of exposing an unbounded script view.
    pub fn limit_data(self, max_output_bytes: usize) -> Result<Self, ToolError> {
        if let Some(data) = &self.data {
            let asked = json_len(data)
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            return Ok(self.limit_data_with_size(max_output_bytes, asked));
        }
        Ok(self)
    }

    /// Apply the data budget using a previously measured serialized JSON size.
    /// `asked` must describe the current data, measured with [`json_len`].
    ///
    /// Text that fits, but not together with the note about the data, keeps
    /// its end, where summaries and exit codes are.
    pub fn limit_data_with_size(mut self, max_output_bytes: usize, asked: usize) -> Self {
        if self.data.is_some() && asked > max_output_bytes {
            self.data = None;
            let note = dropped_data_note(max_output_bytes, asked);
            self.text = if self.text.len() > max_output_bytes {
                crate::tool::truncate(
                    note + &self.text,
                    max_output_bytes.saturating_sub(crate::tool::TRUNCATION_MARKER.len()),
                )
            } else {
                let room = max_output_bytes.saturating_sub(note.len());
                let text = LongText::whole(self.text).within(room, |bytes| {
                    format!("[{bytes} bytes left out here; ask for less to read them]")
                });
                note + &text
            };
        }
        self
    }

    pub fn into_tool_output(self, metadata: ToolMetadata) -> Result<ToolOutput, ToolError> {
        let data = self
            .data
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
        Ok(Rendered {
            text: self.text,
            data,
            failed: self.failed,
            assets: self.assets,
        }
        .into_json_output(metadata))
    }
}

impl Rendered<serde_json::Value> {
    /// Move already-encoded structured data into the SDK output without
    /// serializing it through another JSON value.
    pub fn into_json_output(self, mut metadata: ToolMetadata) -> ToolOutput {
        for asset in self.assets {
            metadata = metadata.asset(asset);
        }
        let mut output = ToolOutput::text(self.text).metadata(metadata);
        if let Some(data) = self.data {
            output = output.with_structured_content(data);
        }
        if self.failed {
            output.failed()
        } else {
            output
        }
    }
}

/// Schema for emitted values, including required nullable fields. Inline
/// subschemas keep script-facing returns free of definition indirection.
pub fn output_schema<T: JsonSchema>() -> serde_json::Value {
    // JsonSchema's identity contract distinguishes schemas, including generic
    // parameters, without imposing a new 'static bound on callers.
    type SchemaCell = Arc<OnceLock<serde_json::Value>>;
    static SCHEMAS: LazyLock<RwLock<HashMap<Cow<'static, str>, SchemaCell>>> =
        LazyLock::new(RwLock::default);
    let id = T::schema_id();
    let cached = SCHEMAS
        .read()
        .expect("output schema cache")
        .get(&id)
        .cloned();
    let cell = cached.unwrap_or_else(|| {
        SCHEMAS
            .write()
            .expect("output schema cache")
            .entry(id)
            .or_default()
            .clone()
    });
    cell.get_or_init(|| {
        let mut settings = SchemaSettings::draft2020_12().for_serialize();
        settings.inline_subschemas = true;
        let mut schema: serde_json::Value =
            settings.into_generator().into_root_schema_for::<T>().into();
        if let Some(object) = schema.as_object_mut() {
            object.remove("$schema");
            object.remove("title");
        }
        schema
    })
    .clone()
}
