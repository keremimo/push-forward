//! Replays what the Go code drew (crates/compare/rec, format in its README): same calls, same bytes.
//! No Go, no Docker. Case differs: its picture goes to target/compare, for `record.sh --show CASE`.

use push_draw::widgets::*;
use push_draw::{
    Canvas, FRAME_H, FRAME_W, Frame, Rgba, decode, encode, encode_fit, layout, new_frame, palette,
    text, to_wire,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// What a screen shows and its lights. Not drawing: step 4 of the plan tests them.
const NOT_DRAWING: [&str; 12] = [
    "input",
    "leds",
    "homeLEDs",
    "update check",
    "loadSuiIcon",
    "again",
    "newStars",
    "stepStars",
    "blend",
    "prepLines",
    "asciiLine",
    "asciiOnly",
];

fn recording(name: &str) -> Vec<Vec<Value>> {
    let path = format!("{REPO}/crates/compare/rec/{name}");
    let all = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    all.lines()
        .map(|l| serde_json::from_str(l).expect(l))
        .collect()
}

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn add(mut self, bytes: impl IntoIterator<Item = u8>) -> Self {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
        self
    }
    fn text(self) -> String {
        format!("{:016x}", self.0)
    }
}

fn bytes(c: &Canvas) -> impl Iterator<Item = u8> {
    c.pixels().iter().flat_map(|p| [p.r, p.g, p.b, p.a])
}

fn hash(c: &Canvas) -> String {
    Fnv::new().add(bytes(c)).text()
}

fn hash_frame(f: &Frame) -> String {
    Fnv::new().add(f.iter().copied()).text()
}

fn str(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("no text: {v}"))
}

fn int(v: &Value) -> i32 {
    v.as_i64()
        .and_then(|n| n.try_into().ok())
        .unwrap_or_else(|| panic!("no number: {v}"))
}

fn float(v: &Value) -> f64 {
    str(v)
        .parse()
        .unwrap_or_else(|_| panic!("no number with a point: {v}"))
}

fn colour(v: &Value) -> Rgba {
    let n = str(v)
        .strip_prefix('#')
        .and_then(|h| u32::from_str_radix(h, 16).ok());
    let [r, g, b, a] = n.unwrap_or_else(|| panic!("no colour: {v}")).to_be_bytes();
    Rgba { r, g, b, a }
}

fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or_else(|| panic!("no list: {v}"))
}

/// Fields of a struct. Missing = not set. A field nobody asks for is a mistake here.
struct Fields<'a>(BTreeMap<&'a str, &'a Value>);

impl<'a> Fields<'a> {
    fn of(v: &'a Value) -> Self {
        Self(
            v.as_object()
                .unwrap_or_else(|| panic!("no struct: {v}"))
                .iter()
                .map(|(k, v)| (k.as_str(), v))
                .collect(),
        )
    }
    fn get<T: Default>(&mut self, name: &str, read: impl Fn(&'a Value) -> T) -> T {
        self.0.remove(name).map(read).unwrap_or_default()
    }
    fn end(self) {
        assert!(self.0.is_empty(), "fields not read: {:?}", self.0.keys());
    }
}

fn read<'a, T>(v: &'a Value, f: impl Fn(&mut Fields<'a>) -> T) -> T {
    let mut fields = Fields::of(v);
    let out = f(&mut fields);
    fields.end();
    out
}

fn theme(v: &Value) -> Theme {
    read(v, |f| Theme {
        black: f.get("Black", colour),
        white: f.get("White", colour),
        gray: f.get("Gray", colour),
        dark_gray: f.get("DarkGray", colour),
        select: f.get("Select", colour),
        dir_color: f.get("DirColor", colour),
        accent: f.get("Accent", colour),
        on_color: f.get("OnColor", colour),
        off_color: f.get("OffColor", colour),
        crumb_bg: f.get("CrumbBg", colour),
        crumb_col: f.get("CrumbCol", colour),
        status_bg: f.get("StatusBg", colour),
        status_col: f.get("StatusCol", colour),
    })
}

fn knob(v: &Value) -> Knob<'_> {
    read(v, |f| Knob {
        label: f.get("Label", str),
        value: f.get("Value", float),
        min: f.get("Min", float),
        max: f.get("Max", float),
        color: f.get("Color", colour),
        value_scale: f.get("ValueScale", int),
        bipolar: f.get("Bipolar", |v| v == true),
    })
}

fn kv_row(v: &Value) -> KvRow<'_> {
    read(v, |f| KvRow {
        label: f.get("Label", str),
        value: f.get("Value", str),
        value_col: f.get("ValueCol", colour),
    })
}

fn header(v: &Value) -> HeaderCol<'_> {
    read(v, |f| HeaderCol {
        col: f.get("Col", int),
        label: f.get("Label", str),
        toggle: f.get("Toggle", |v| v == true),
        on: f.get("On", |v| v == true),
        name: f.get("Name", str),
        value: f.get("Value", str),
        value_color: f.get("ValueColor", colour),
    })
}

fn button(v: &Value) -> SoftButton<'_> {
    read(v, |f| SoftButton {
        label: f.get("Label", str),
        state: f.get("State", |v| match int(v) {
            0 => SoftButtonState::Neutral,
            1 => SoftButtonState::On,
            2 => SoftButtonState::Off,
            3 => SoftButtonState::Confirm,
            n => panic!("button state {n}"),
        }),
        group: f.get("Group", int),
        color: f.get("Color", colour),
    })
}

#[derive(Default)]
struct Known {
    themes: HashMap<String, Theme>,
    icons: HashMap<String, Canvas>,
}

impl Known {
    fn theme(&self, v: &Value) -> Theme {
        // one that has no name stands there in full
        v.as_str()
            .map_or_else(|| theme(v), |name| self.themes[name])
    }

    fn rows<'a>(&'a self, v: &'a Value) -> Vec<ListRow<'a>> {
        list(v)
            .iter()
            .map(|r| {
                read(r, |f| ListRow {
                    icon: f.get("Icon", |v| Some(&self.icons[str(v)])),
                    text: f.get("Text", str),
                    bg: f.get("Bg", colour),
                    text_col: f.get("TextCol", colour),
                })
            })
            .collect()
    }

    fn view<'a>(&self, v: &'a Value, rows_name: &str, rows: &'a [ListRow<'a>]) -> ListView<'a> {
        read(v, |f| {
            f.get(rows_name, |_| ());
            ListView {
                rows,
                cursor: f.get("Cursor", int),
                scroll: f.get("Scroll", int),
                breadcrumb: f.get("Breadcrumb", str),
                status: f.get("Status", str),
                empty_text: f.get("EmptyText", str),
            }
        })
    }

    /// Does one call. Gives back what the function gives back. None: not a function that draws.
    fn call(&self, c: &mut Canvas, name: &str, a: &[Value]) -> Option<Option<i32>> {
        let i = |n: usize| int(&a[n]);
        let mut gives = None;
        match name {
            "FillRect" => c.fill(i(0), i(1), i(2), i(3), colour(&a[4])),
            "DrawIcon" => c.icon(&self.icons[str(&a[0])], i(1), i(2)),
            "Draw" => text::draw(c, i(0), i(1), str(&a[2]), colour(&a[3])),
            "DrawScaled" => text::draw_scaled(c, i(0), i(1), i(2), str(&a[3]), colour(&a[4])),
            "DrawBorder" => draw_border(c, i(0), i(1), i(2), i(3), colour(&a[4])),
            "DrawHLine" => draw_hline(c, i(0), i(1), i(2), colour(&a[3])),
            "DrawVLine" => draw_vline(c, i(0), i(1), i(2), colour(&a[3])),
            "DrawMeter" => draw_meter(
                c,
                i(0),
                i(1),
                i(2),
                i(3),
                float(&a[4]),
                colour(&a[5]),
                colour(&a[6]),
            ),
            "DrawMeterV" => draw_meter_v(
                c,
                i(0),
                i(1),
                i(2),
                i(3),
                float(&a[4]),
                colour(&a[5]),
                colour(&a[6]),
            ),
            "DrawHeader" => draw_header(c, &self.theme(&a[0]), i(1), i(2), i(3), str(&a[4])),
            "DrawStatusBar" => draw_status_bar(
                c,
                &self.theme(&a[0]),
                i(1),
                i(2),
                i(3),
                str(&a[4]),
                a[5] == true,
            ),
            "DrawArc" => draw_arc(c, i(0), i(1), i(2), float(&a[3]), colour(&a[4])),
            "DrawPadGrid" => {
                let (cols, cells) = (i(3), list(&a[5]));
                draw_pad_grid(c, i(0), i(1), i(2), cols, i(4), |col, row| {
                    colour(&cells[(row * cols + col) as usize])
                });
            }
            "DrawKnob" => draw_knob(c, &self.theme(&a[0]), i(1), i(2), i(3), &knob(&a[4])),
            "DrawKnobFull" => draw_knob_full(c, &self.theme(&a[0]), i(1), i(2), i(3), &knob(&a[4])),
            "DrawKnobArc" => draw_knob_arc(c, &self.theme(&a[0]), i(1), i(2), i(3), &knob(&a[4])),
            "DrawFader" => draw_fader(c, &self.theme(&a[0]), i(1), i(2), i(3), i(4), &knob(&a[5])),
            "DrawEnvelope" => {
                let points: Vec<f64> = list(&a[4]).iter().map(float).collect();
                draw_envelope(c, i(0), i(1), i(2), i(3), &points, colour(&a[5]));
            }
            "DrawBreadcrumbBar" => {
                gives = Some(draw_breadcrumb_bar(
                    c,
                    &self.theme(&a[0]),
                    i(1),
                    i(2),
                    str(&a[3]),
                    str(&a[4]),
                ));
            }
            "DrawListRows" => {
                let rows = self.rows(&a[5]);
                gives = Some(draw_list_rows(
                    c,
                    &self.theme(&a[0]),
                    i(1),
                    i(2),
                    i(3),
                    i(4),
                    &rows,
                    i(6),
                    i(7),
                ));
            }
            "DrawListCols" => {
                let cols = self.rows(&a[5]);
                gives = Some(draw_list_cols(
                    c,
                    &self.theme(&a[0]),
                    i(1),
                    i(2),
                    i(3),
                    i(4),
                    &cols,
                    i(6),
                    i(7),
                ));
            }
            "DrawScrollbar" => {
                draw_scrollbar(c, &self.theme(&a[0]), i(1), i(2), i(3), i(4), i(5), i(6))
            }
            "DrawScrollbarH" => {
                draw_scrollbar_h(c, &self.theme(&a[0]), i(1), i(2), i(3), i(4), i(5), i(6))
            }
            "RenderList" => {
                let rows = a[1].get("Rows").map(|r| self.rows(r)).unwrap_or_default();
                render_list(
                    c,
                    &self.theme(&a[0]),
                    &self.view(&a[1], "Rows", &rows),
                    i(2),
                    i(3),
                    i(4),
                    i(5),
                );
            }
            "RenderListH" => {
                let cols = a[1].get("Cols").map(|r| self.rows(r)).unwrap_or_default();
                let view = self.view(&a[1], "Cols", &cols);
                render_list_h(c, &self.theme(&a[0]), &view, i(2), i(3), i(4), i(5), i(6));
            }
            "DrawKVRows" => {
                let rows: Vec<KvRow> = list(&a[6]).iter().map(kv_row).collect();
                draw_kv_rows(c, &self.theme(&a[0]), i(1), i(2), i(3), i(4), i(5), &rows);
            }
            "DrawBotStrip" => {
                let b: Vec<SoftButton> = list(&a[5]).iter().map(button).collect();
                let b = b.try_into().unwrap_or_else(|_| panic!("not 8 buttons"));
                draw_bot_strip(
                    c,
                    &self.theme(&a[0]),
                    i(1),
                    i(2),
                    i(3),
                    i(4),
                    &b,
                    str(&a[6]),
                );
            }
            "DimImage" => dim_image(c, float(&a[0])),
            "DrawOnOffBox" => {
                gives = Some(draw_on_off_box(
                    c,
                    &self.theme(&a[0]),
                    i(1),
                    i(2),
                    str(&a[3]),
                    a[4] == true,
                ));
            }
            "DrawTouchHeader" => {
                let cols: Vec<HeaderCol> = list(&a[1]).iter().map(header).collect();
                draw_touch_header(c, &self.theme(&a[0]), &cols);
            }
            _ => return None,
        }
        Some(gives)
    }
}

/// Functions that give a number or a text. None: not one of them.
fn pure(name: &str, a: &[Value]) -> Option<Value> {
    let i = |n: usize| int(&a[n]);
    Some(match name {
        "Width" => text::width(str(&a[0])).into(),
        "WidthScaled" => text::width_scaled(str(&a[0]), i(1)).into(),
        // Go: a number below 0 is 0
        "Truncate" => text::truncate(str(&a[0]), i(1).max(0) as usize)
            .into_owned()
            .into(),
        "ColWidth" => layout::col_width(i(0)).into(),
        "ColSpan" => <[i32; 2]>::from(layout::col_span(i(0), i(1), i(2)))
            .to_vec()
            .into(),
        "Content" => {
            let (top, bottom) = read(&a[2], |f| (f.get("TopH", int), f.get("BottomH", int)));
            let r = layout::content(i(0), i(1), top, bottom);
            vec![r.x, r.y, r.x + r.w, r.y + r.h].into()
        }
        _ => return None,
    })
}

fn new_canvas(line: &[Value]) -> Canvas {
    let mut c = Canvas::new(int(&line[1]) as usize, int(&line[2]) as usize);
    match str(&line[3]) {
        "clear" => {}
        "pattern" => {
            for (n, p) in c.pixels_mut().iter_mut().enumerate() {
                let [r, g, b, a] =
                    [0, 1, 2, 3].map(|k| ((n * 4 + k) * 7 + (n * 4 + k) / 256 * 13) as u8);
                *p = Rgba { r, g, b, a };
            }
        }
        g => panic!("ground {g}"),
    }
    c
}

fn new_icon(line: &[Value]) -> Canvas {
    let mut c = Canvas::new(int(&line[2]) as usize, int(&line[3]) as usize);
    let hex = str(&line[4]);
    assert_eq!(hex.len(), c.pixels().len() * 8);
    for (n, p) in c.pixels_mut().iter_mut().enumerate() {
        let [r, g, b, a] = u32::from_str_radix(&hex[n * 8..n * 8 + 8], 16)
            .expect("hex")
            .to_be_bytes();
        *p = Rgba { r, g, b, a };
    }
    c
}

/// Leaves the picture where record.sh --show searches it.
fn keep(case: &str, c: &Canvas) {
    let dir = Path::new(REPO).join("target/compare");
    let mut out = format!("{} {}\n", c.width(), c.height()).into_bytes();
    out.extend(bytes(c));
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        dir.join(format!("{}.rgba", case.replace(['/', ' '], "_"))),
        out,
    );
}

#[derive(Default)]
struct Seen {
    cases: usize,
    pictures: usize,
    frames: usize,
    /// Go's usual theme, compared with ours
    themes: usize,
    functions: BTreeSet<String>,
    /// no line of the case is about drawing
    other: BTreeSet<String>,
    bad: Vec<String>,
}

fn replay(file: &str) -> Seen {
    let (mut known, mut seen, mut frame) = (Known::default(), Seen::default(), new_frame());
    let mut case = String::new();
    let mut canvas: Option<Canvas> = None;
    let mut checked = true;
    let lines = recording(file);
    for line in &lines {
        let word = str(&line[0]);
        // before the word "case": these belong to the file
        match word {
            "theme" => {
                let t = theme(&line[2]);
                if line[1] == "default" {
                    assert_eq!(t, Theme::DEFAULT);
                    seen.themes += 1;
                }
                known.themes.insert(str(&line[1]).into(), t);
                continue;
            }
            "icon" => {
                known.icons.insert(str(&line[1]).into(), new_icon(line));
                continue;
            }
            "case" => {
                if !checked {
                    seen.other.insert(case.clone());
                }
                case = str(&line[1]).into();
                (canvas, checked) = (None, false);
                seen.cases += 1;
                continue;
            }
            // the only input that is a frame. The rule stands there as text
            "input" if case.starts_with("FromBGR565/") => {
                assert_eq!(line[1], "word n is n*7 mod 65536, low byte first");
                assert_eq!(int(&line[2]) as usize, frame.len() / 2);
                for (n, p) in frame.chunks_exact_mut(2).enumerate() {
                    p.copy_from_slice(&((n * 7) as u16).to_le_bytes());
                }
                continue;
            }
            w if NOT_DRAWING.contains(&w) => continue,
            _ => {}
        }
        checked = true;
        let mut same = |what: &str, got: &str, want: &Value| {
            if got != want {
                seen.bad.push(format!("{case}: {what}: {got}, Go: {want}"));
            }
            got == want
        };
        match word {
            "canvas" => canvas = Some(new_canvas(line)),
            "pixels" => {
                let c = canvas.as_mut().expect("canvas");
                for run in list(&line[2]).chunks_exact(3) {
                    for x in 0..int(&run[2]) {
                        c.set(int(&run[0]) + x, int(&run[1]), colour(&line[1]));
                    }
                }
            }
            "end" => {
                let c = canvas.take();
                if let Some(c) = &c
                    && !same("picture", &hash(c), &line[1])
                {
                    keep(&case, c);
                }
                assert_eq!(c.is_none(), line[1].is_null(), "{case}");
                seen.pictures += usize::from(c.is_some());
                if !line[2].is_null() {
                    // no picture: Go sends a black frame
                    encode_fit(&c.unwrap_or(Canvas::new(FRAME_W, FRAME_H)), &mut frame);
                    same("frame", &hash_frame(&frame), &line[2]);
                    seen.frames += 1;
                }
            }
            "ToBGR565" => {
                encode_fit(canvas.as_ref().expect("canvas"), &mut frame);
                let both = Fnv::new().add([&frame[..], &frame[..]].concat()).text();
                same("both frames", &both, &line[2]);
            }
            "EncodeFrame" => {
                encode(canvas.as_ref().expect("canvas"), &mut frame);
                same("frame", &hash_frame(&frame), &line[2]);
            }
            "FromBGR565" | "DecodeRGBA" => {
                same("the frame to read", &hash_frame(&frame), &line[1][0]);
                let mut c = Canvas::new(FRAME_W, FRAME_H);
                decode(&frame, &mut c);
                same(word, &hash(&c), &line[2]);
            }
            "ToWire" => {
                same("the frame to send", &hash_frame(&frame), &line[1][0]);
                let mut wire = new_frame();
                to_wire(&frame, &mut wire);
                same(word, &hash_frame(&wire), &line[2]);
            }
            "basicfont" => {
                let mut c = Canvas::new(7, 13);
                text::draw_basic(&mut c, 0, 0, 1, str(&line[1]), WHITE);
                same(
                    &line[1].to_string(),
                    &picture(&c),
                    &line[2].to_string().into(),
                );
            }
            "paletteRGB" => {
                // Push Manager's own function: a name that is not there gives gray_blue
                let n = palette::index(str(&line[1])).or(palette::index("gray_blue"));
                assert_eq!(n.map(palette::rgb), Some(colour(&line[2])), "{line:?}");
            }
            _ => {
                let args = list(&line[1]);
                if let Some(got) = pure(word, args) {
                    same(
                        &line[1].to_string(),
                        &got.to_string(),
                        &line[2].to_string().into(),
                    );
                } else {
                    let c = canvas
                        .as_mut()
                        .unwrap_or_else(|| panic!("{case}: {word} without canvas"));
                    let got = known
                        .call(c, word, args)
                        .unwrap_or_else(|| panic!("{case}: {word}: not known"));
                    let got = got.map_or("nothing".into(), |n| n.to_string());
                    let want = line.get(2).map_or("nothing".into(), Value::to_string);
                    same("gives", &got, &want.into());
                }
            }
        }
        seen.functions.insert(word.into());
    }
    if !checked {
        seen.other.insert(case);
    }
    assert!(
        seen.bad.is_empty(),
        "{} differ:\n{}",
        seen.bad.len(),
        seen.bad[..seen.bad.len().min(30)].join("\n")
    );
    assert_eq!(seen.themes, 1);
    let count = |w: &str| lines.iter().filter(|l| l[0] == w).count();
    assert_eq!(seen.cases, count("case"));
    assert_eq!(
        seen.frames,
        lines
            .iter()
            .filter(|l| l[0] == "end" && !l[2].is_null())
            .count()
    );
    assert_eq!(
        seen.pictures,
        lines
            .iter()
            .filter(|l| l[0] == "end" && !l[1].is_null())
            .count()
    );
    println!(
        "{file}: {} cases, {} pictures, {} frames, {} without drawing",
        seen.cases,
        seen.pictures,
        seen.frames,
        seen.other.len()
    );
    seen
}

const WHITE: Rgba = Rgba {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};

/// ["..#..", ...] as text, like the recordings.
fn picture(c: &Canvas) -> String {
    let rows: Vec<String> = c
        .pixels()
        .chunks(c.width())
        .map(|r: &[Rgba]| r.iter().map(|p| if p.a != 0 { '#' } else { '.' }).collect())
        .collect();
    Value::from(rows).to_string()
}

#[test]
fn drawing() {
    let seen = replay("draw.txt");
    assert!(
        seen.cases >= 6476 && seen.other.is_empty(),
        "{:?}",
        seen.other
    );
    // all functions of FUNCTIONS in overlay.py, and the codec
    assert!(seen.functions.len() >= 43, "{:?}", seen.functions);
}

#[test]
fn screens() {
    let seen = replay("screens.txt");
    assert!(seen.cases >= 328);
    // helpers of Push Manager, they draw nothing. Any other case without drawing is a mistake here
    let kinds: BTreeSet<&str> = seen
        .other
        .iter()
        .map(|n| n.split('/').next().unwrap_or(n))
        .collect();
    let helpers = BTreeSet::from(["asciiLine", "blend", "icon", "prepLines", "stars"]);
    assert!(kinds.is_subset(&helpers), "{kinds:?}");
}

/// Messages: pixels in the recording, because Push Manager sets them itself. draw_basic is for them.
#[test]
fn messages() {
    let lines = recording("screens.txt");
    let (mut case, mut input, mut done) = ("", None, 0);
    for line in &lines {
        match str(&line[0]) {
            "case" => (case, input) = (str(&line[1]), None),
            "input" => input = line.get(1),
            "end" if case.starts_with("message/") && !line[1].is_null() => {
                let input = input.expect("input");
                let lines: Vec<(&str, i32)> = match input.as_str() {
                    Some(s) => vec![(s, 2)],
                    None => list(input)
                        .iter()
                        .map(|l| read(l, |f| (f.get("Text", str), f.get("Scale", int))))
                        .collect(),
                };
                assert_eq!(hash(&message(&lines)), line[1], "{case}");
                done += 1;
            }
            _ => {}
        }
    }
    assert!(done >= 11, "{done}");
}

/// As renderOSDFrameLines: lines in the middle, 6 px between.
fn message(lines: &[(&str, i32)]) -> Canvas {
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    let lines: Vec<_> = lines
        .iter()
        .filter(|(s, scale)| !s.is_empty() && *scale > 0)
        .collect();
    let high =
        lines.iter().map(|(_, scale)| 13 * scale).sum::<i32>() + 6 * (lines.len() as i32 - 1);
    let mut y = (160 - high) / 2;
    for &&(s, scale) in &lines {
        let w = (s.chars().count() as i32 * 7 - 1) * scale;
        let x = (960 - w) / 2;
        c.fill(
            x,
            y,
            w,
            13 * scale,
            Rgba {
                a: 255,
                ..Rgba::default()
            },
        );
        text::draw_basic(&mut c, x, y, scale, s, WHITE);
        y += 13 * scale + 6;
    }
    c
}

/// Colours and letters. The other tables belong to push-midi.
#[test]
fn tables() {
    let mut seen = BTreeMap::<String, usize>::new();
    let named = &palette::NAMES[..90]; // the last 4 are for the light of buttons
    for line in recording("tables.txt") {
        let word = str(&line[0]);
        match word {
            "ColorForIndex" => {
                let (n, want) = (int(&line[1][0]) as u8, &line[2]);
                assert_eq!(palette::rgb(n), colour(&want[2]), "{line:?}");
                let n = n.min(127);
                let name = named
                    .iter()
                    .find(|e| e.1 == n)
                    .map_or(format!("hw_{n}"), |e| e.0.into());
                assert_eq!((n, name.as_str()), (int(&want[0]) as u8, str(&want[1])));
            }
            "ColorByName" => {
                let want = (line[2][1] == true).then(|| int(&line[2][0]) as u8);
                assert_eq!(palette::index(str(&line[1][0])), want, "{line:?}");
            }
            "Palette" => {
                let (name, n) = named[seen.get(word).copied().unwrap_or(0)];
                assert_eq!((n, name), (int(&line[1]) as u8, str(&line[2])));
                assert_eq!(palette::rgb(n), colour(&line[3]));
            }
            "Tamzen" => {
                // here the letter starts one row lower: base line under row 10 of 13, first row is 1
                let mut c = Canvas::new(7, 13);
                text::draw(&mut c, 0, 10, str(&line[1]), WHITE);
                assert_eq!(picture(&c), line[2].to_string(), "{line:?}");
            }
            _ => continue,
        }
        *seen.entry(word.into()).or_default() += 1;
    }
    let seen: Vec<_> = seen.iter().map(|(k, n)| (k.as_str(), *n)).collect();
    assert_eq!(
        seen,
        [
            ("ColorByName", 99),
            ("ColorForIndex", 256),
            ("Palette", 90),
            ("Tamzen", 69)
        ]
    );
}

/// Small letters of Tamzen are in fonts.bin, but nothing draws them: Go makes capitals too. So the
/// file is compared as a whole. Other fonts on purpose: fonts.sh, then the new number here.
#[test]
fn letters() {
    for small in 'a'..='z' {
        let [mut a, mut b] = [(); 2].map(|()| Canvas::new(7, 13));
        text::draw(&mut a, 0, 11, &small.to_string(), WHITE);
        text::draw(
            &mut b,
            0,
            11,
            &small.to_ascii_uppercase().to_string(),
            WHITE,
        );
        assert!(
            a.pixels() == b.pixels() && a.pixels().contains(&WHITE),
            "{small}"
        );
    }
    let file = include_bytes!("../src/fonts.bin");
    assert_eq!(Fnv::new().add(*file).text(), "b8a4ed5e81d0bfd0");
}
