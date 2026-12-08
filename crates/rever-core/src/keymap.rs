use std::{collections::BTreeMap, fs::read_to_string, io::ErrorKind, path::Path};

use rever_model::Binding;
use tracing::warn;

use crate::settings::line_of;

pub fn load(path: &Path) -> Result<Vec<Binding>, String> {
    read(path).inspect_err(|text| warn!(error = ?text, "keymap read failed"))
}

fn read(path: &Path) -> Result<Vec<Binding>, String> {
    let text = match read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("keymap.toml: {error}")),
    };
    let tables: BTreeMap<String, BTreeMap<String, String>> = toml_edit::de::from_str(&text)
        .map_err(|error| {
            let line = line_of(&text, error.span());
            format!("keymap.toml line {line}: {}", error.message())
        })?;

    let mut bindings = Vec::new();
    for (context, keys) in tables {
        for (keystrokes, action) in keys {
            bindings.push(Binding {
                context: context.clone(),
                keystrokes,
                action,
            });
        }
    }
    Ok(bindings)
}
