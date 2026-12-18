//! One LOD of an xmodel as the linker builds it (C# `XModelLodSlots`; Dragon `src/conv/xmodel/plan.rs::lod_list`): an
//! authored LOD reads its own file at 100%; an auto-generated one reads the previous LOD's file, decimated to a percent.

use std::collections::{BTreeMap, HashMap};

use super::gdt::parse_f64;

/// A source of GDT field values, looked up by the exact (case-sensitive) key.
pub trait FieldSource {
    fn field(&self, key: &str) -> Option<&str>;
}

impl FieldSource for HashMap<String, String> {
    fn field(&self, key: &str) -> Option<&str> {
        self.get(key).map(String::as_str)
    }
}

impl FieldSource for BTreeMap<String, String> {
    fn field(&self, key: &str) -> Option<&str> {
        self.get(key).map(String::as_str)
    }
}

/// One slot of the LOD list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XModelLodSlot {
    /// LOD index (0 = the high LOD).
    pub index: usize,
    /// GDT file value (relative to `model_export`): for an auto LOD, the previous LOD's file.
    pub file: String,
    /// 100 for an authored LOD, else the auto LOD percent (0-100).
    pub percent: i32,
    pub autogen: bool,
}

/// File field, auto flag and auto percent of each slot, in LOD order (the case-sensitive GDT keys). A GDT stores only
/// values that differ from the GDF, so a missing percent is xmodel.gdf's default (50, 25, then 13).
const SLOTS: [(&str, &str, &str, f64); 8] = [
    ("filename", "", "", 100.0),
    ("mediumLod", "autogenMediumLod", "autogenMediumLodPercent", 50.0),
    ("lowLod", "autogenLowLod", "autogenLowLodPercent", 25.0),
    ("lowestLod", "autogenLowestLod", "autogenLowestLodPercent", 13.0),
    ("lod4File", "autogenLod4", "autogenLod4Percent", 13.0),
    ("lod5File", "autogenLod5", "autogenLod5Percent", 13.0),
    ("lod6File", "autogenLod6", "autogenLod6Percent", 13.0),
    ("lod7File", "autogenLod7", "autogenLod7Percent", 13.0),
];

pub struct XModelLodSlots;

impl XModelLodSlots {
    /// The LODs of an xmodel entry, up to the first slot that has neither a file nor auto-generate (the linker fails a
    /// model with a later LOD after such a gap; the preview just stops there). Never fails.
    pub fn read(fields: &dyn FieldSource) -> Vec<XModelLodSlot> {
        let mut list: Vec<XModelLodSlot> = Vec::new();
        let mut previous = String::new();
        for (file_key, auto_key, pct_key, default_pct) in SLOTS {
            let auto = !auto_key.is_empty() && int(fields, auto_key) != 0;
            let (file, percent);
            if auto {
                if previous.is_empty() {
                    break;
                }
                file = previous.clone();
                percent = float(fields, pct_key, default_pct).round_ties_even().clamp(0.0, 100.0) as i32;
            } else {
                file = fields.field(file_key).map(|v| v.trim().to_string()).unwrap_or_default();
                if file.is_empty() {
                    break;
                }
                percent = 100;
            }
            list.push(XModelLodSlot { index: list.len(), file: file.clone(), percent, autogen: auto });
            previous = file;
        }
        list
    }

    /// True when any LOD of `fields` is auto-generated.
    pub fn has_autogen(fields: &dyn FieldSource) -> bool {
        Self::read(fields).iter().any(|s| s.autogen)
    }
}

fn float(fields: &dyn FieldSource, key: &str, fallback: f64) -> f64 {
    fields.field(key).and_then(parse_f64).unwrap_or(fallback)
}

fn int(fields: &dyn FieldSource, key: &str) -> i32 {
    float(fields, key, 0.0) as i32
}
