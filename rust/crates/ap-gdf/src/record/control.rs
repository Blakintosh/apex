//! The handles a script gets back from the recording asset: the chainable control `AddEntry_*` and
//! `GetEntryControl` return, and the variable `GetEntryVariable` returns. A handle over no entry (a query for a key
//! never added) is a harmless dummy.

use std::rc::Rc;

use super::{EntryKind, RecordedButton, RecordingAsset};
use crate::value::{Host, HostError, Scalar, Value};

/// A chainable control over one entry (`.SetTitle( … ).Show( false )`).
pub struct EntryControl {
    asset: Rc<RecordingAsset>,
    entry: Option<usize>,
}

impl EntryControl {
    pub(crate) fn new(asset: Rc<RecordingAsset>, entry: Option<usize>) -> Self {
        EntryControl { asset, entry }
    }

    /// Applies a modifier or answers a query. `this` is the control itself, for chaining.
    fn apply(&self, this: Value, method: &str, a: &[Value]) -> Value {
        let first = a.first();
        let str0 = || first.map_or_else(|| "".into(), Value::as_str);
        let Some(i) = self.entry else {
            return match method {
                "GetTitle" | "GetToolTip" | "GetValue" => Value::from(""),
                "GetSave" | "GetShow" | "GetEnable" | "IsValid" => Value::Bool(true),
                "IsSpecified" | "GetBool" => Value::Bool(false),
                "GetInt" | "ToInt" => Value::Int(0),
                "GetFloat" => Value::Float(0.0),
                _ => this,
            };
        };
        // Reads that mark the value as read.
        match method {
            "GetValue" => return Value::Str(self.asset.read(i).as_str()),
            "GetBool" => return Value::Bool(self.asset.read(i).as_bool()),
            "GetInt" | "ToInt" => return Value::Int(self.asset.read(i).as_long()),
            "GetFloat" => return Value::Float(self.asset.read(i).as_double()),
            _ => {}
        }
        let mut st = self.asset.state.borrow_mut();
        let e = &mut st.arena[i];
        match method {
            "SetShowAlpha" => {
                if let Some(v) = first {
                    e.show_alpha = v.as_bool();
                }
            }
            "SetLabels" => e.labels = Some(a.iter().map(|v| v.as_str().to_string()).collect()),
            "SetTitle" => e.title = Some(str0().to_string()),
            "SetToolTip" => e.tool_tip = Some(str0().to_string()),
            "SetStep" => {
                if let Some(v) = first {
                    e.step = v.as_double();
                    e.step_set = true;
                }
            }
            "SetSave" => {
                if let Some(v) = first {
                    e.save = v.as_bool();
                }
            }
            "SetRelativePath" => {
                if let Some(v) = first {
                    e.relative_path = v.as_str().to_string();
                }
            }
            "SetFileFilter" => {
                if let Some(v) = first {
                    e.file_filter = v.as_str().to_string();
                }
            }
            "AddButton" if e.kind == EntryKind::ButtonGroup && a.len() > 2 => {
                e.buttons.get_or_insert_with(Vec::new).push(RecordedButton {
                    label: a[0].as_str().to_string(),
                    callback: a[2].as_str().to_string(),
                    param: a.get(3).map_or_else(String::new, |v| v.as_str().to_string()),
                });
            }
            // Establishes the default: never replaces a value seeded from a real asset.
            "SetDefaultValue" => {
                if let Some(v) = first
                    && !e.seeded
                {
                    e.value = Scalar::Str(v.as_str());
                }
            }
            "SetValue" | "UpdateSavedValue" => {
                if let Some(v) = first {
                    e.value = Scalar::Str(v.as_str());
                }
            }
            "Show" => e.visible = first.is_none_or(Value::as_bool),
            "Enable" => e.enabled = first.is_none_or(Value::as_bool),
            "SetBool" => {
                if let Some(v) = first {
                    e.value = Scalar::Bool(v.as_bool());
                }
            }
            "SetInt" => {
                if let Some(v) = first {
                    e.value = Scalar::Int(v.as_long());
                }
            }
            "SetFloat" => {
                if let Some(v) = first {
                    e.value = Scalar::Float(v.as_double());
                }
            }
            "GetTitle" => return Value::from(e.title.clone().unwrap_or_default()),
            "GetToolTip" => return Value::from(e.tool_tip.clone().unwrap_or_default()),
            "GetSave" => return Value::Bool(e.save),
            "GetShow" => return Value::Bool(e.visible),
            "GetEnable" => return Value::Bool(e.enabled),
            "IsValid" => return Value::Bool(true),
            "IsSpecified" => return Value::Bool(false),
            // Every other modifier is recorded and ignored.
            _ => {}
        }
        this
    }
}

impl Host for EntryControl {
    fn invoke(self: Rc<Self>, method: &str, a: &[Value]) -> Result<Value, HostError> {
        let this = Value::Host(self.clone());
        Ok(self.apply(this, method, a))
    }

    fn type_name(&self) -> &'static str {
        "Apex.Editor.Services.Gdf.EntryControl"
    }
}

/// A variable handle (`GetEntryVariable`): reads and writes an entry's value. Over no entry it holds a value of its
/// own. Any other call (`.Show`, `.Enable`, `.SetSave`) acts on the entry as its control would.
pub struct EntryVariable {
    asset: Rc<RecordingAsset>,
    entry: Option<usize>,
    floating: std::cell::RefCell<Scalar>,
}

impl EntryVariable {
    pub(crate) fn new(asset: Rc<RecordingAsset>, entry: Option<usize>) -> Self {
        EntryVariable { asset, entry, floating: std::cell::RefCell::default() }
    }

    fn get(&self) -> Scalar {
        match self.entry {
            Some(i) => self.asset.read(i),
            None => self.floating.borrow().clone(),
        }
    }

    fn set(&self, v: Scalar) {
        match self.entry {
            Some(i) => self.asset.state.borrow_mut().arena[i].value = v,
            None => *self.floating.borrow_mut() = v,
        }
    }
}

impl Host for EntryVariable {
    fn invoke(self: Rc<Self>, method: &str, a: &[Value]) -> Result<Value, HostError> {
        let first = a.first();
        Ok(match method {
            "GetValue" => Value::Str(self.get().as_str()),
            "GetBool" => Value::Bool(self.get().as_bool()),
            "GetInt" | "ToInt" => Value::Int(self.get().as_long()),
            "GetFloat" => Value::Float(self.get().as_double()),
            "SetValue" => {
                self.set(Scalar::Str(first.map_or_else(|| "".into(), Value::as_str)));
                Value::Null
            }
            "SetInt" => {
                self.set(Scalar::Int(first.map_or(0, Value::as_long)));
                Value::Null
            }
            "SetBool" => {
                self.set(Scalar::Bool(first.is_some_and(Value::as_bool)));
                Value::Null
            }
            "SetFloat" => {
                self.set(Scalar::Float(first.map_or(0.0, Value::as_double)));
                Value::Null
            }
            _ => match self.entry {
                None => Value::Null,
                Some(i) => {
                    let control = Rc::new(EntryControl::new(self.asset.clone(), Some(i)));
                    control.invoke(method, a)?
                }
            },
        })
    }

    fn type_name(&self) -> &'static str {
        "Apex.Editor.Services.Gdf.EntryVariable"
    }
}
