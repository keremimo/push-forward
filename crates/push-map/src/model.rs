//! What differs between Push 2 and Push 3.

use crate::buttons as b;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Model {
    Push2,
    Push3,
}

impl Model {
    /// From USB product number.
    pub fn from_product(id: u16) -> Option<Model> {
        match id {
            0x1967 => Some(Model::Push2),
            0x1969 => Some(Model::Push3),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Model::Push2 => "Push 2",
            Model::Push3 => "Push 3",
        }
    }

    /// Turns. 15 is swing on Push 2, but press on tempo on Push 3: 127 there is no step left.
    pub fn is_encoder(self, cc: u8) -> bool {
        match (self, cc) {
            (Model::Push2, 15) => true,
            (Model::Push2, b::CC_JOG_WHEEL) => false,
            _ => b::is_encoder(cc),
        }
    }

    /// Name of button or encoder. None: this Push has no such control.
    pub fn control(self, cc: u8) -> Option<&'static str> {
        match (self, cc) {
            (Model::Push2, 15) => Some("Swing encoder turn"),
            (Model::Push2, b::CC_SELECT_MAIN) => Some("Master"),
            (Model::Push2, b::CC_STOP_CLIPS) => Some("Stop Clip"),
            (Model::Push2, 52) => Some("Add Device"),
            (Model::Push2, 53) => Some("Add Track"),
            (Model::Push2, 87) => Some("New"),
            (Model::Push2, 111) => Some("Browse"),
            (
                Model::Push2,
                b::CC_JOG_WHEEL
                | b::CC_SET
                | b::CC_HELP
                | b::CC_SAVE
                | b::CC_LOCK
                | b::CC_DPAD_CENTER
                | b::CC_NEW
                | b::CC_JOG_CLICK_LEFT
                | b::CC_JOG_PRESS
                | b::CC_JOG_CLICK_RIGHT
                | b::CC_ADD
                | b::CC_SWAP
                | b::CC_SESSION_VIEW
                | b::CC_CAPTURE,
            ) => None,
            (Model::Push3, b::CC_TEMPO_PRESS) => Some("Tempo encoder press"),
            (Model::Push3, b::CC_VOLUME_PRESS) => Some("Volume encoder press"),
            _ => shared(cc),
        }
    }

    /// Name of touch sensor. None for pads.
    pub fn touch(self, note: u8) -> Option<&'static str> {
        Some(match (self, note) {
            (_, b::NOTE_ENCODER_1_TOUCH) => "Encoder 1 touch",
            (_, b::NOTE_ENCODER_2_TOUCH) => "Encoder 2 touch",
            (_, b::NOTE_ENCODER_3_TOUCH) => "Encoder 3 touch",
            (_, b::NOTE_ENCODER_4_TOUCH) => "Encoder 4 touch",
            (_, b::NOTE_ENCODER_5_TOUCH) => "Encoder 5 touch",
            (_, b::NOTE_ENCODER_6_TOUCH) => "Encoder 6 touch",
            (_, b::NOTE_ENCODER_7_TOUCH) => "Encoder 7 touch",
            (_, b::NOTE_ENCODER_8_TOUCH) => "Encoder 8 touch",
            (_, b::NOTE_VOLUME_TOUCH) => "Volume wheel touch",
            (Model::Push2, 9) => "Swing encoder touch",
            (_, b::NOTE_TEMPO_TOUCH) => "Tempo wheel touch",
            (Model::Push3, b::NOTE_JOG_TOUCH) => "Jog wheel touch",
            (_, b::NOTE_TOUCH_STRIP) => "Touch strip touch",
            (Model::Push3, b::NOTE_DPAD_CENTER_TOUCH) => "D-Pad center touch",
            _ => return None,
        })
    }

    /// Light takes a colour of the palette, as pads do. All others are white: value = how bright.
    pub fn is_rgb(self, cc: u8) -> bool {
        let only_push_2 = matches!(
            cc,
            b::CC_STOP_CLIPS | b::CC_MUTE | b::CC_SOLO | b::CC_PLAY | b::CC_RECORD | b::CC_AUTOMATE
        );
        b::is_rgb(cc) || (self == Model::Push2 && only_push_2)
    }

    /// Controls that turn dark with "all lights off": all but encoders, lowest number first. Has
    /// presses on Push 3's tempo and volume too: no light there, no harm.
    pub fn lights(self) -> impl Iterator<Item = u8> {
        (0..128).filter(move |&cc| self.control(cc).is_some() && !self.is_encoder(cc))
    }
}

/// Same number, same name on both, or only on Push 3.
fn shared(cc: u8) -> Option<&'static str> {
    Some(match cc {
        b::CC_SCREEN_TOP_1 => "Screen top 1",
        b::CC_SCREEN_TOP_2 => "Screen top 2",
        b::CC_SCREEN_TOP_3 => "Screen top 3",
        b::CC_SCREEN_TOP_4 => "Screen top 4",
        b::CC_SCREEN_TOP_5 => "Screen top 5",
        b::CC_SCREEN_TOP_6 => "Screen top 6",
        b::CC_SCREEN_TOP_7 => "Screen top 7",
        b::CC_SCREEN_TOP_8 => "Screen top 8",
        b::CC_SCREEN_BOT_1 => "Screen bottom 1",
        b::CC_SCREEN_BOT_2 => "Screen bottom 2",
        b::CC_SCREEN_BOT_3 => "Screen bottom 3",
        b::CC_SCREEN_BOT_4 => "Screen bottom 4",
        b::CC_SCREEN_BOT_5 => "Screen bottom 5",
        b::CC_SCREEN_BOT_6 => "Screen bottom 6",
        b::CC_SCREEN_BOT_7 => "Screen bottom 7",
        b::CC_SCREEN_BOT_8 => "Screen bottom 8",
        b::CC_ENCODER_1 => "Encoder 1 turn",
        b::CC_ENCODER_2 => "Encoder 2 turn",
        b::CC_ENCODER_3 => "Encoder 3 turn",
        b::CC_ENCODER_4 => "Encoder 4 turn",
        b::CC_ENCODER_5 => "Encoder 5 turn",
        b::CC_ENCODER_6 => "Encoder 6 turn",
        b::CC_ENCODER_7 => "Encoder 7 turn",
        b::CC_ENCODER_8 => "Encoder 8 turn",
        b::CC_VOLUME => "Volume wheel turn",
        b::CC_TEMPO => "Tempo wheel turn",
        b::CC_JOG_WHEEL => "Jog wheel turn",
        b::CC_JOG_PRESS => "Jog press",
        b::CC_JOG_CLICK_LEFT => "Jog click left",
        b::CC_JOG_CLICK_RIGHT => "Jog click right",
        b::CC_DPAD_UP => "D-Pad up",
        b::CC_DPAD_RIGHT => "D-Pad right",
        b::CC_DPAD_DOWN => "D-Pad down",
        b::CC_DPAD_LEFT => "D-Pad left",
        b::CC_DPAD_CENTER => "D-Pad center",
        b::CC_SET => "Set",
        b::CC_SETTINGS => "Settings",
        b::CC_HELP => "Help",
        b::CC_USER_MODE => "User Mode",
        b::CC_DEVICE_VIEW => "Device View",
        b::CC_MIXER_VIEW => "Mixer View",
        b::CC_CLIP_VIEW => "Clip View",
        b::CC_SESSION_VIEW => "Session View",
        b::CC_SHIFT => "Shift",
        b::CC_SELECT => "Select",
        b::CC_UNDO => "Undo",
        b::CC_SAVE => "Save",
        b::CC_ADD => "Add",
        b::CC_SWAP => "Swap",
        b::CC_LOCK => "Lock",
        b::CC_STOP_CLIPS => "Stop Clips",
        b::CC_MUTE => "Mute",
        b::CC_SOLO => "Solo",
        b::CC_SELECT_MAIN => "Select (main)",
        b::CC_TAP_TEMPO => "Tap Tempo",
        b::CC_METRONOME => "Metronome",
        b::CC_QUANTIZE => "Quantize",
        b::CC_FIXED_LENGTH => "Fixed Length",
        b::CC_AUTOMATE => "Automate",
        b::CC_NEW => "New",
        b::CC_CAPTURE => "Capture",
        b::CC_RECORD => "Record",
        b::CC_PLAY => "Play",
        b::CC_SCENE_14 => "Scene 1/4",
        b::CC_SCENE_14T => "Scene 1/4t",
        b::CC_SCENE_18 => "Scene 1/8",
        b::CC_SCENE_18T => "Scene 1/8t",
        b::CC_SCENE_116 => "Scene 1/16",
        b::CC_SCENE_116T => "Scene 1/16t",
        b::CC_SCENE_132 => "Scene 1/32",
        b::CC_SCENE_132T => "Scene 1/32t",
        b::CC_REPEAT => "Repeat",
        b::CC_ACCENT => "Accent",
        b::CC_SCALE => "Scale",
        b::CC_LAYOUT => "Layout",
        b::CC_NOTE => "Note",
        b::CC_SESSION => "Session",
        b::CC_DOUBLE_LOOP => "Double Loop",
        b::CC_DUPLICATE => "Duplicate",
        b::CC_CONVERT => "Convert",
        b::CC_DELETE => "Delete",
        b::CC_OCTAVE_UP => "Octave Up",
        b::CC_OCTAVE_DOWN => "Octave Down",
        b::CC_PAGE_LEFT => "Page Left",
        b::CC_PAGE_RIGHT => "Page Right",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buttons;

    #[test]
    fn model_from_product() {
        assert_eq!(Model::from_product(0x1967), Some(Model::Push2));
        assert_eq!(Model::from_product(0x1969), Some(Model::Push3));
        assert_eq!(Model::from_product(0x1234), None);
        assert_eq!(Model::Push2.name(), "Push 2");
        assert_eq!(Model::Push3.name(), "Push 3");
    }

    #[test]
    fn controller_15_and_111_differ() {
        assert!(Model::Push2.is_encoder(15) && !Model::Push3.is_encoder(15));
        assert_eq!(Model::Push2.control(15), Some("Swing encoder turn"));
        assert_eq!(Model::Push3.control(15), Some("Tempo encoder press"));
        assert_eq!(Model::Push2.control(111), Some("Browse"));
        assert_eq!(Model::Push3.control(111), Some("Volume encoder press"));
    }

    #[test]
    fn a_push_names_only_what_it_has() {
        for cc in [32, 33, 34, 65, 70, 80, 81, 82, 83, 91, 92, 93, 94, 95] {
            assert_eq!(Model::Push2.control(cc), None, "{cc}");
            assert!(Model::Push3.control(cc).is_some(), "{cc}");
        }
        for cc in [52, 53, 87] {
            assert!(Model::Push2.control(cc).is_some(), "{cc}");
            assert_eq!(Model::Push3.control(cc), None, "{cc}");
        }
        assert!(!Model::Push2.is_encoder(70) && Model::Push3.is_encoder(70));
        assert_eq!(Model::Push2.touch(9), Some("Swing encoder touch"));
        assert_eq!(Model::Push3.touch(9), None);
        for note in [11, 13] {
            assert_eq!(Model::Push2.touch(note), None, "{note}");
            assert!(Model::Push3.touch(note).is_some(), "{note}");
        }
    }

    #[test]
    fn every_number_is_safe_and_names_are_ascii() {
        for model in [Model::Push2, Model::Push3] {
            for n in 0..=255 {
                for name in [model.control(n), model.touch(n)].into_iter().flatten() {
                    assert!(name.is_ascii() && !name.is_empty());
                }
                assert!(!buttons::is_pad(n) || model.touch(n).is_none());
                assert!(!model.is_encoder(n) || model.control(n).is_some(), "{n}");
            }
        }
    }

    #[test]
    fn lights_are_buttons_only() {
        for model in [Model::Push2, Model::Push3] {
            let all: Vec<u8> = model.lights().collect();
            assert!(all.is_sorted() && all.iter().all(|&cc| !model.is_encoder(cc)));
            assert!((20..=27).chain(102..=109).all(|cc| all.contains(&cc)));
        }
        let push3: Vec<u8> = Model::Push3.lights().collect();
        assert!(buttons::LIGHTS.iter().all(|cc| push3.contains(cc)));
    }
}
