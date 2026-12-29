//! Numbers of Push 3's buttons, encoders and pads. All on channel 0. Buttons are controllers: 127
//! pressed, 0 let go. More: docs/push3-button-map.md.

// Above the screen, left to right
pub const CC_SCREEN_TOP_1: u8 = 102;
pub const CC_SCREEN_TOP_2: u8 = 103;
pub const CC_SCREEN_TOP_3: u8 = 104;
pub const CC_SCREEN_TOP_4: u8 = 105;
pub const CC_SCREEN_TOP_5: u8 = 106;
pub const CC_SCREEN_TOP_6: u8 = 107;
pub const CC_SCREEN_TOP_7: u8 = 108;
pub const CC_SCREEN_TOP_8: u8 = 109;

// Below the screen, left to right
pub const CC_SCREEN_BOT_1: u8 = 20;
pub const CC_SCREEN_BOT_2: u8 = 21;
pub const CC_SCREEN_BOT_3: u8 = 22;
pub const CC_SCREEN_BOT_4: u8 = 23;
pub const CC_SCREEN_BOT_5: u8 = 24;
pub const CC_SCREEN_BOT_6: u8 = 25;
pub const CC_SCREEN_BOT_7: u8 = 26;
pub const CC_SCREEN_BOT_8: u8 = 27;

// Encoders 1 to 8, volume, tempo: how far they turned, see [`decode_rel`]
pub const CC_ENCODER_1: u8 = 71;
pub const CC_ENCODER_2: u8 = 72;
pub const CC_ENCODER_3: u8 = 73;
pub const CC_ENCODER_4: u8 = 74;
pub const CC_ENCODER_5: u8 = 75;
pub const CC_ENCODER_6: u8 = 76;
pub const CC_ENCODER_7: u8 = 77;
pub const CC_ENCODER_8: u8 = 78;
pub const CC_VOLUME: u8 = 79;
pub const CC_TEMPO: u8 = 14;

// Encoders pressed in
pub const CC_TEMPO_PRESS: u8 = 15;
pub const CC_VOLUME_PRESS: u8 = 111;

// A finger on it: note on with 127, then 0. Note 9 does not exist on Push 3
pub const NOTE_ENCODER_1_TOUCH: u8 = 0;
pub const NOTE_ENCODER_2_TOUCH: u8 = 1;
pub const NOTE_ENCODER_3_TOUCH: u8 = 2;
pub const NOTE_ENCODER_4_TOUCH: u8 = 3;
pub const NOTE_ENCODER_5_TOUCH: u8 = 4;
pub const NOTE_ENCODER_6_TOUCH: u8 = 5;
pub const NOTE_ENCODER_7_TOUCH: u8 = 6;
pub const NOTE_ENCODER_8_TOUCH: u8 = 7;
pub const NOTE_VOLUME_TOUCH: u8 = 8;
pub const NOTE_TEMPO_TOUCH: u8 = 10;

// Jog wheel. Turns like an encoder
pub const CC_JOG_WHEEL: u8 = 70;
pub const NOTE_JOG_TOUCH: u8 = 11;
pub const CC_JOG_PRESS: u8 = 94;
pub const CC_JOG_CLICK_LEFT: u8 = 93;
pub const CC_JOG_CLICK_RIGHT: u8 = 95;

// Arrow pad
pub const CC_DPAD_UP: u8 = 46;
pub const CC_DPAD_RIGHT: u8 = 45;
pub const CC_DPAD_DOWN: u8 = 47;
pub const CC_DPAD_LEFT: u8 = 44;
pub const CC_DPAD_CENTER: u8 = 91;
pub const NOTE_DPAD_CENTER_TOUCH: u8 = 13;

// Touch strip. Where the finger is comes as pitch bend
pub const NOTE_TOUCH_STRIP: u8 = 12;

// Top right
pub const CC_SET: u8 = 80;
pub const CC_SETTINGS: u8 = 30;
pub const CC_HELP: u8 = 81;
pub const CC_USER_MODE: u8 = 59;

// Views
pub const CC_DEVICE_VIEW: u8 = 110;
pub const CC_MIXER_VIEW: u8 = 112;
pub const CC_CLIP_VIEW: u8 = 113;
pub const CC_SESSION_VIEW: u8 = 34;

// Held with others
pub const CC_SHIFT: u8 = 49;
pub const CC_SELECT: u8 = 48;

// Edit
pub const CC_UNDO: u8 = 119;
pub const CC_SAVE: u8 = 82;
pub const CC_ADD: u8 = 32;
pub const CC_SWAP: u8 = 33;

// Tracks
pub const CC_LOCK: u8 = 83;
pub const CC_STOP_CLIPS: u8 = 29;
pub const CC_MUTE: u8 = 60;
pub const CC_SOLO: u8 = 61;
pub const CC_SELECT_MAIN: u8 = 28;

// Transport
pub const CC_TAP_TEMPO: u8 = 3;
pub const CC_METRONOME: u8 = 9;
pub const CC_QUANTIZE: u8 = 116;
pub const CC_FIXED_LENGTH: u8 = 90;
pub const CC_AUTOMATE: u8 = 89;
pub const CC_NEW: u8 = 92;
pub const CC_CAPTURE: u8 = 65;
pub const CC_RECORD: u8 = 86;
pub const CC_PLAY: u8 = 85;

// Column of the scenes, bottom to top: 1/4 to 1/32t
pub const CC_SCENE_14: u8 = 36;
pub const CC_SCENE_14T: u8 = 37;
pub const CC_SCENE_18: u8 = 38;
pub const CC_SCENE_18T: u8 = 39;
pub const CC_SCENE_116: u8 = 40;
pub const CC_SCENE_116T: u8 = 41;
pub const CC_SCENE_132: u8 = 42;
pub const CC_SCENE_132T: u8 = 43;

// Modes
pub const CC_REPEAT: u8 = 56;
pub const CC_ACCENT: u8 = 57;
pub const CC_SCALE: u8 = 58;
pub const CC_LAYOUT: u8 = 31;
pub const CC_NOTE: u8 = 50;
pub const CC_SESSION: u8 = 51;

// Loop and clip
pub const CC_DOUBLE_LOOP: u8 = 117;
pub const CC_DUPLICATE: u8 = 88;
pub const CC_CONVERT: u8 = 35;
pub const CC_DELETE: u8 = 118;

// Octave and page
pub const CC_OCTAVE_UP: u8 = 55;
pub const CC_OCTAVE_DOWN: u8 = 54;
pub const CC_PAGE_LEFT: u8 = 62;
pub const CC_PAGE_RIGHT: u8 = 63;

// Pads: notes, from bottom left to top right
pub const PAD_NOTE_MIN: u8 = 36;
pub const PAD_NOTE_MAX: u8 = 99;

/// All buttons with a light. Encoders, jog wheel and touch strip have none.
pub const LIGHTS: [u8; 74] = [
    CC_SCREEN_TOP_1,
    CC_SCREEN_TOP_2,
    CC_SCREEN_TOP_3,
    CC_SCREEN_TOP_4,
    CC_SCREEN_TOP_5,
    CC_SCREEN_TOP_6,
    CC_SCREEN_TOP_7,
    CC_SCREEN_TOP_8,
    CC_SCREEN_BOT_1,
    CC_SCREEN_BOT_2,
    CC_SCREEN_BOT_3,
    CC_SCREEN_BOT_4,
    CC_SCREEN_BOT_5,
    CC_SCREEN_BOT_6,
    CC_SCREEN_BOT_7,
    CC_SCREEN_BOT_8,
    CC_SCENE_14,
    CC_SCENE_14T,
    CC_SCENE_18,
    CC_SCENE_18T,
    CC_SCENE_116,
    CC_SCENE_116T,
    CC_SCENE_132,
    CC_SCENE_132T,
    CC_SET,
    CC_SETTINGS,
    CC_HELP,
    CC_USER_MODE,
    CC_DEVICE_VIEW,
    CC_MIXER_VIEW,
    CC_CLIP_VIEW,
    CC_SESSION_VIEW,
    CC_SHIFT,
    CC_SELECT,
    CC_UNDO,
    CC_SAVE,
    CC_ADD,
    CC_SWAP,
    CC_LOCK,
    CC_STOP_CLIPS,
    CC_MUTE,
    CC_SOLO,
    CC_SELECT_MAIN,
    CC_TAP_TEMPO,
    CC_METRONOME,
    CC_QUANTIZE,
    CC_FIXED_LENGTH,
    CC_AUTOMATE,
    CC_NEW,
    CC_CAPTURE,
    CC_RECORD,
    CC_PLAY,
    CC_REPEAT,
    CC_ACCENT,
    CC_SCALE,
    CC_LAYOUT,
    CC_NOTE,
    CC_SESSION,
    CC_DOUBLE_LOOP,
    CC_DUPLICATE,
    CC_CONVERT,
    CC_DELETE,
    CC_OCTAVE_UP,
    CC_OCTAVE_DOWN,
    CC_PAGE_LEFT,
    CC_PAGE_RIGHT,
    CC_DPAD_UP,
    CC_DPAD_RIGHT,
    CC_DPAD_DOWN,
    CC_DPAD_LEFT,
    CC_DPAD_CENTER,
    CC_JOG_PRESS,
    CC_JOG_CLICK_LEFT,
    CC_JOG_CLICK_RIGHT,
];

/// Push 3. For Push 2 too: `Model::is_rgb`. Light takes a colour of the palette, as pads do. All
/// others are white: value = how bright.
pub fn is_rgb(cc: u8) -> bool {
    matches!(cc, CC_SCREEN_TOP_1..=CC_SCREEN_TOP_8 | CC_SCREEN_BOT_1..=CC_SCREEN_BOT_8 | CC_SCENE_14..=CC_SCENE_132T)
}

/// Column and row from 0, from bottom left. Outside the 8x8 pads: some other number, as in Go.
pub fn pad_note(col: i32, row: i32) -> u8 {
    row.wrapping_mul(8)
        .wrapping_add(col)
        .wrapping_add(PAD_NOTE_MIN.into()) as u8
}

pub fn is_pad(note: u8) -> bool {
    (PAD_NOTE_MIN..=PAD_NOTE_MAX).contains(&note)
}

/// Column and row of a pad. Ask [`is_pad`] first: other notes give numbers outside 0 to 7.
pub fn pad_coord(note: u8) -> (i32, i32) {
    let n = i32::from(note) - i32::from(PAD_NOTE_MIN);
    (n % 8, n / 8)
}

/// Turns. Not the presses on tempo (15) and volume (111): they are buttons.
pub fn is_encoder(cc: u8) -> bool {
    matches!(cc, CC_ENCODER_1..=CC_VOLUME | CC_TEMPO | CC_JOG_WHEEL)
}

/// How far an encoder turned: 1 = one step to the right, 127 = one to the left. Fast turn: more.
pub fn decode_rel(value: u8) -> i32 {
    let v = i32::from(value);
    if v < 64 { v } else { v - 128 }
}

/// 0-127 to `lo`-`hi`. `lo` above `hi`: the other way round.
pub fn scale(value: u8, lo: u8, hi: u8) -> u8 {
    let (v, lo, hi) = (i32::from(value), i32::from(lo), i32::from(hi));
    (lo + v * (hi - lo) / 127) as u8
}

/// Between `a` and `b`, whichever is larger. `i32::clamp` panics if `a` is.
pub fn clamp(value: i32, a: i32, b: i32) -> i32 {
    value.max(a.min(b)).min(a.max(b))
}
