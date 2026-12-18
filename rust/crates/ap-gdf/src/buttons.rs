//! APE's deffile buttons (`Asset.AddEntry_ButtonGroup( id ).AddButton( label, icon, "void Callback( asset Asset,
//! const string& param )", param )`, C# `DeffileButtons`). A click calls the callback against the asset's current
//! values; the values it writes come back as one edit. The callback never sees the asset's record: it reads through
//! `value_of` and writes into its own table, so it can run off the UI thread while a question it asked waits.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::ast::Program;
use crate::ci::{CiMap, CiSet};
use crate::interp;
use crate::num::format_double;
use crate::record::{Recording, RecordingAsset};
use crate::schema::AssetSchema;
use crate::techset::TechsetdefLibrary;
use crate::text::{clean_title, utf16_len};
use crate::value::{Host, HostError, MAX_CHARS, Value};

/// One button of a group: its label, the script function it calls and the text it passes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeffileButton {
    pub label: String,
    pub callback: String,
    pub param: String,
}

/// A ButtonGroup as this asset's `GenerateUI` left it: its section, the property it sits above (`anchor_key`; at
/// the section's end when `None`), the next property in any section (`next_key`: a section of buttons alone goes
/// before that one's), its title, whether it shows, and its buttons in deffile order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeffileButtonGroup {
    pub name: String,
    pub title: String,
    pub tool_tip: Option<String>,
    pub category: String,
    pub anchor_key: Option<String>,
    pub next_key: Option<String>,
    pub visible: bool,
    pub enabled: bool,
    pub buttons: Vec<DeffileButton>,
}

/// What a callback did: the values it wrote, the keys it cleared (`ClearSpecified`: back to what they inherit,
/// unless a later write sets them), the keys it read, the entry it scrolled to, and why it stopped early.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DeffileButtonRun {
    pub written: CiMap<String>,
    pub cleared: CiSet,
    pub read: CiSet,
    pub scroll_to: Option<String>,
    pub error: Option<String>,
}

/// What a callback asks of the app. `read_text_file` is APE's `ReadTextFile( path )`: read only, inside the install
/// (relative to AssetWorks, else the install root), anything else reading as no lines. The clipboard is APE's own
/// (destructibledef's Copy and Paste), app-wide.
pub trait ButtonServices {
    /// `MessageBox( text, "OK" | "YESNO" )`: "OK", "YES" or "NO". May block; an error stops the script.
    fn message_box(&self, text: &str, buttons: &str) -> Result<String, String>;
    /// `ShowXModelInfo( name )`.
    fn show_xmodel_info(&self, asset_name: &str);
    /// The file's lines, or none.
    fn read_text_file(&self, path: &str) -> Vec<String>;
    fn clipboard_get(&self, key: &str) -> String;
    fn clipboard_set(&self, key: &str, value: &str);
}

/// A key's value as the asset holds it now, or what it inherits: supplied by the app.
pub type ValueOf = Rc<dyn Fn(&str) -> String>;

/// The groups an asset's run laid out, the values its entries hold that the schema doesn't define (a ButtonGroup's
/// own value, xmodel's numLods: a callback reads it), and which of those the run saves. Types without buttons get
/// nothing at all.
pub fn collect(schema: &AssetSchema, rec: &Recording) -> (Vec<DeffileButtonGroup>, CiMap<String>, CiSet) {
    let mut groups = Vec::new();
    let mut unsaved = CiMap::new();
    let mut kept = CiSet::new();
    let has_buttons = rec
        .entries()
        .any(|e| e.kind == crate::record::EntryKind::ButtonGroup && e.buttons.as_ref().is_some_and(|b| !b.is_empty()));
    if !has_buttons {
        return (groups, unsaved, kept);
    }
    let ordered: Vec<_> = rec.entries_in_form_order().into_iter().filter(|e| !e.dead).collect();
    let is_property = |e: &crate::record::RecordedEntry| !e.kind.is_layout() && schema.find(e.primary_name()).is_some();
    for (i, e) in ordered.iter().enumerate() {
        for name in &e.names {
            if !name.is_empty() && schema.find(name).is_none() {
                unsaved.try_add(name, e.value.as_str().to_string());
                if e.save && !e.kind.is_layout() {
                    kept.add(name);
                }
            }
        }
        let Some(buttons) =
            e.buttons.as_ref().filter(|b| e.kind == crate::record::EntryKind::ButtonGroup && !b.is_empty())
        else {
            continue;
        };
        // The property registered next in the same section: the group sits right above it. And the next in any
        // section, for a group whose section has no property of its own (bonuszmdata's "Add Skipto").
        let (mut anchor, mut next) = (None, None);
        for later in &ordered[i + 1..] {
            if anchor.is_some() {
                break;
            }
            if is_property(later) {
                next.get_or_insert_with(|| later.primary_name().to_owned());
                if later.category == e.category {
                    anchor = Some(later.primary_name().to_owned());
                }
            }
        }
        groups.push(DeffileButtonGroup {
            name: e.primary_name().to_owned(),
            title: clean_title(e.title.as_deref()).unwrap_or_default(),
            tool_tip: e.tool_tip.clone().filter(|t| !t.is_empty()),
            category: e.category.clone(),
            anchor_key: anchor,
            next_key: next,
            visible: e.visible,
            enabled: e.enabled,
            buttons: buttons
                .iter()
                .map(|b| DeffileButton { label: b.label.clone(), callback: b.callback.clone(), param: b.param.clone() })
                .collect(),
        });
    }
    (groups, unsaved, kept)
}

/// The script function a button calls: "void AddItem( asset Asset, const string& params )" → "AddItem".
pub fn function_name(callback: &str) -> &str {
    let head = callback.split_once('(').map_or(callback, |(h, _)| h).trim();
    head.rfind([' ', '\t']).map_or(head, |i| &head[i + 1..])
}

/// Everything a button's run needs besides the program.
pub struct ButtonRequest<'a> {
    pub asset_name: &'a str,
    /// The asset's effective values, for the quiet `GenerateUI` run ahead of the callback.
    pub values: Arc<CiMap<String>>,
    pub value_of: ValueOf,
    pub inherited_of: ValueOf,
    pub button: &'a DeffileButton,
    pub services: Rc<dyn ButtonServices>,
    pub techsets: Option<Arc<dyn TechsetdefLibrary>>,
    /// Polled during the run: true once the callback is past its time limit (not counting time spent waiting on
    /// the user). The caller owns the clock.
    pub overdue: Option<&'a dyn Fn() -> bool>,
}

/// Runs a button's callback.
pub fn run(program: &Program, req: ButtonRequest<'_>) -> DeffileButtonRun {
    let asset = Rc::new(ButtonAsset {
        name: req.asset_name.to_owned(),
        value_of: req.value_of,
        inherited_of: req.inherited_of,
        state: RefCell::default(),
    });
    let functions = Rc::new(ButtonFunctions { services: req.services });
    let generated = Rc::new(RecordingAsset::seeded(req.asset_name, req.values, req.techsets));
    let error = interp::call(
        program,
        function_name(&req.button.callback),
        asset.clone(),
        functions,
        Some(generated),
        req.overdue,
        vec![Value::from(req.button.param.as_str())],
    );
    let st = std::mem::take(&mut *asset.state.borrow_mut());
    DeffileButtonRun { written: st.written, cleared: st.cleared, read: st.reads, scroll_to: st.scroll_to, error }
}

struct ButtonFunctions {
    services: Rc<dyn ButtonServices>,
}

fn arg(a: &[Value], i: usize) -> String {
    a.get(i).map_or_else(String::new, |v| v.as_str().to_string())
}

impl Host for ButtonFunctions {
    fn invoke(self: Rc<Self>, method: &str, a: &[Value]) -> Result<Value, HostError> {
        Ok(match method {
            "MessageBox" => Value::from(self.services.message_box(&arg(a, 0), &arg(a, 1)).map_err(HostError)?),
            "ReadTextFile" => {
                let lines = self.services.read_text_file(&arg(a, 0)).into_iter().map(Value::from).collect();
                Value::Array(Rc::new(RefCell::new(lines)))
            }
            "GetClipboardData" => Value::from(self.services.clipboard_get(&arg(a, 0))),
            "SetClipboardData" => {
                self.services.clipboard_set(&arg(a, 0), &arg(a, 1));
                Value::Null
            }
            "ShowXModelInfo" => {
                self.services.show_xmodel_info(&arg(a, 0));
                Value::Null
            }
            _ => Value::Null,
        })
    }

    fn type_name(&self) -> &'static str {
        "Apex.Editor.Services.Gdf.DeffileButtons+ButtonFunctions"
    }
}

#[derive(Default)]
struct ButtonState {
    written: CiMap<String>,
    cleared: CiSet,
    reads: CiSet,
    scroll_to: Option<String>,
}

/// The `asset` a callback is handed: reads see its own writes, then the asset's values.
struct ButtonAsset {
    name: String,
    value_of: ValueOf,
    inherited_of: ValueOf,
    state: RefCell<ButtonState>,
}

impl ButtonAsset {
    fn get(&self, key: &str) -> String {
        let mut st = self.state.borrow_mut();
        if let Some(v) = st.written.get(key) {
            return v.clone();
        }
        st.reads.add(key);
        let cleared = st.cleared.contains(key);
        drop(st);
        if cleared { (self.inherited_of)(key) } else { (self.value_of)(key) }
    }

    fn set(&self, key: &str, value: String) -> Result<(), HostError> {
        if key.is_empty() {
            return Ok(());
        }
        if utf16_len(&value) > MAX_CHARS {
            return Err(HostError(format!(
                "the script wrote more than {}M characters to {key}",
                MAX_CHARS / (1024 * 1024)
            )));
        }
        self.state.borrow_mut().written.insert(key, value);
        Ok(())
    }

    /// `ClearSpecified`: the key goes back to what it inherits; a later write in the same run sets it again.
    fn clear(&self, key: &str) {
        if key.is_empty() {
            return;
        }
        let mut st = self.state.borrow_mut();
        st.written.remove(key);
        st.cleared.add(key);
    }
}

impl Host for ButtonAsset {
    fn invoke(self: Rc<Self>, method: &str, a: &[Value]) -> Result<Value, HostError> {
        let key = arg(a, 0);
        Ok(match method {
            "GetEntryValue" => Value::from(self.get(&key)),
            "GetEntryBool" => Value::Bool(Value::from(self.get(&key)).as_bool()),
            "GetEntryInt" => Value::Int(Value::from(self.get(&key)).as_long()),
            "GetEntryFloat" => Value::Float(Value::from(self.get(&key)).as_double()),
            "GetEntryControl" | "GetEntryVariable" => Value::Host(Rc::new(KeyHandle { asset: self.clone(), key })),
            "GetName" => Value::from(self.name.as_str()),
            "ScrollToEntry" => {
                self.state.borrow_mut().scroll_to = Some(key);
                Value::Null
            }
            _ => Value::Null,
        })
    }

    fn type_name(&self) -> &'static str {
        "Apex.Editor.Services.Gdf.DeffileButtons+ButtonAsset"
    }
}

/// `GetEntryControl` / `GetEntryVariable` over one key in a callback; display calls (`Show`, `Enable`…) do nothing.
struct KeyHandle {
    asset: Rc<ButtonAsset>,
    key: String,
}

impl Host for KeyHandle {
    fn invoke(self: Rc<Self>, method: &str, a: &[Value]) -> Result<Value, HostError> {
        let first = a.first().cloned().unwrap_or_default();
        let this = Value::Host(self.clone());
        let (asset, key) = (&self.asset, self.key.as_str());
        Ok(match method {
            "GetValue" => Value::from(asset.get(key)),
            "GetBool" => Value::Bool(Value::from(asset.get(key)).as_bool()),
            "GetInt" | "ToInt" => Value::Int(Value::from(asset.get(key)).as_long()),
            "GetFloat" => Value::Float(Value::from(asset.get(key)).as_double()),
            "SetValue" => {
                asset.set(key, first.as_str().to_string())?;
                this
            }
            "SetInt" => {
                asset.set(key, first.as_long().to_string())?;
                this
            }
            "SetBool" => {
                asset.set(key, if first.as_bool() { "1" } else { "0" }.to_owned())?;
                this
            }
            "SetFloat" => {
                asset.set(key, format_double(first.as_double()))?;
                this
            }
            "ClearSpecified" => {
                asset.clear(key);
                this
            }
            "IsValid" | "GetShow" | "GetEnable" | "GetSave" => Value::Bool(true),
            // ForceSpecified, UpdateSavedValue, Show, Enable, SetValid…
            _ => this,
        })
    }

    fn type_name(&self) -> &'static str {
        "Apex.Editor.Services.Gdf.DeffileButtons+KeyHandle"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_names_from_callbacks() {
        assert_eq!(function_name("void AddItem( asset Asset, const string& params )"), "AddItem");
        assert_eq!(function_name("  Spin  "), "Spin");
        assert_eq!(function_name("void\tTabbed()"), "Tabbed");
        assert_eq!(function_name(""), "");
    }
}
