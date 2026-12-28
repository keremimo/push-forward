//! Racks for Push's browser: it lists racks of the User Library, not plugins. A rack here is one plugin with its
//! parameters in order, 8 to a page of Push. For Push Manager (plugins of the user) and `push-device` (add-ons).

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use std::fmt::Write as _;
use std::io::{self, Read, Write as _};

/// The rack around a plugin. `scripts/VST/make-vst3-preset.py` uses the same file.
pub const RACK: &str = include_str!("../../../scripts/VST/templates/vst3-instrument.adg.xml");

/// One encoder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knob {
    pub id: u32,
    pub list: bool,
}

/// `uid`: class of the plugin.
pub fn rack(uid: &str, name: &str, effect: bool, knobs: &[Knob]) -> Result<String, String> {
    let fields = fields(uid).ok_or_else(|| format!("uid {uid:?} is not 32 hex digits"))?;
    let mut xml = if effect { as_effect(RACK) } else { RACK.into() };
    xml = xml.replacen("@PARAMS@", &settings(knobs), 1);
    for (n, field) in fields.iter().enumerate() {
        xml = xml.replacen(&format!("@F{n}@"), &field.to_string(), 1);
    }
    let name = name.replace('&', "&amp;").replace('"', "&quot;");
    Ok(xml.replacen("@NAME@", &name.replace('<', "&lt;"), 1))
}

/// As Live stores a class: four numbers with a sign.
fn fields(uid: &str) -> Option<[i32; 4]> {
    if uid.len() != 32 || !uid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut fields = [0; 4];
    for (n, field) in fields.iter_mut().enumerate() {
        *field = u32::from_str_radix(&uid[n * 8..][..8], 16).ok()? as i32;
    }
    Some(fields)
}

fn settings(knobs: &[Knob]) -> String {
    if knobs.is_empty() {
        return "<ParameterSettings />".into();
    }
    let pad = "\t".repeat(6);
    let mut out = String::from("<ParameterSettings>\n");
    for (n, knob) in knobs.iter().enumerate() {
        let kind = if knob.list { "Enum" } else { "Float" };
        let _ = write!(
            out,
            "{pad}\t<PluginParameterSettings Id=\"{n}\">\n\
             {pad}\t\t<Index Value=\"{n}\" />\n\
             {pad}\t\t<VisualIndex Value=\"{n}\" />\n\
             {pad}\t\t<ParameterId Value=\"{}\" />\n\
             {pad}\t\t<Type Value=\"Plugin{kind}Parameter\" />\n\
             {pad}\t\t<MacroControlIndex Value=\"-1\" />\n\
             {pad}\t\t<MidiControllerRange />\n\
             {pad}\t\t<LomId Value=\"0\" />\n\
             {pad}\t</PluginParameterSettings>\n",
            knob.id
        );
    }
    out + &pad + "</ParameterSettings>"
}

/// What Live's own Audio Effect Racks have different (compared with one of the Core Library, 2026-11-14).
fn as_effect(xml: &str) -> String {
    const NOT_THERE: [&str; 3] = [
        "<ChainSelectorFilterMidiCtrl Value=",
        "<RangeTypeIndex Value=",
        "<ShowsZonesInsteadOfNoteNames Value=",
    ];
    let mut out = String::with_capacity(xml.len());
    let mut zones = false;
    for line in xml.split_inclusive('\n') {
        let text = line.trim();
        zones |= text == "<ZoneSettings>";
        if !zones && !NOT_THERE.iter().any(|no| text.starts_with(no)) {
            out += line;
        }
        zones &= text != "</ZoneSettings>";
    }
    out.replace("InstrumentGroupDevice", "AudioEffectGroupDevice")
        .replace("InstrumentBranchPreset", "AudioEffectBranchPreset")
        .replacen(
            "<DeviceType Value=\"1\" />",
            "<DeviceType Value=\"2\" />",
            1,
        )
        .replacen(
            "<MpeEnabled Value=\"1\" />",
            "<MpeEnabled Value=\"0\" />",
            1,
        )
}

pub fn pack(xml: &str) -> io::Result<Vec<u8>> {
    let mut out = GzEncoder::new(Vec::new(), Compression::default());
    out.write_all(xml.as_bytes())?;
    out.finish()
}

/// The XML again. Limit how much you read: the file can be somebody else's.
pub fn unpack(data: &[u8]) -> impl Read {
    MultiGzDecoder::new(data)
}

/// Name of a file or folder in the browser.
pub fn safe(name: &str) -> String {
    let good = |c: char| c.is_ascii_alphanumeric() || "_ .()-".contains(c);
    let name = name.replace(|c| !good(c), "_");
    match name.trim() {
        name if name.trim_matches('.').is_empty() => "_".into(),
        name => name.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_a_rack() {
        assert!(RACK.contains("<InstrumentGroupDevice"));
        let xml = rack(&"0".repeat(32), "A", true, &[]).unwrap();
        assert!(!xml.contains('@') && !xml.contains("Instrument"));
    }

    #[test]
    fn a_name_cannot_leave_its_folder() {
        for (name, file) in [
            ("Verb (2)", "Verb (2)"),
            ("a/../b", "a_.._b"),
            ("..", "_"),
            (" ", "_"),
            ("\u{dc}b", "_b"),
        ] {
            assert_eq!(safe(name), file);
        }
    }
}
