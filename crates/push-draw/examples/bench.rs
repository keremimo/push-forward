//! The Rust side of crates/compare/bench.sh: the same list screen as its Go side, made into a frame
//! and written to a framebuf file. Arguments: number of frames, the file.
#![forbid(unsafe_code)]

use push_draw::widgets::{
    ListRow, ListView, SoftButton, SoftButtonState, Theme, draw_bot_strip, render_list,
};
use push_draw::{Canvas, FRAME_H, FRAME_W, Rgba, encode, new_frame, text};
use std::os::unix::fs::FileExt;
use std::time::Instant;

fn draw(c: &mut Canvas, names: &[String]) {
    let t = &Theme::DEFAULT;
    c.fill(0, 0, 960, 160, t.black);
    // one tab
    c.fill(
        0,
        0,
        960,
        18,
        Rgba {
            r: 30,
            g: 30,
            b: 30,
            a: 255,
        },
    );
    c.fill(0, 0, 120, 18, t.white);
    text::draw(c, 42, 14, "FILES", t.black);
    let mut buttons = [SoftButton::default(); 8];
    buttons[0].label = "COPY";
    buttons[2] = SoftButton {
        label: "DELETE",
        state: SoftButtonState::Off,
        ..SoftButton::default()
    };
    draw_bot_strip(c, t, 142, 960, 120, 18, &buttons, "");
    let mut rows = [ListRow {
        bg: t.black,
        text_col: t.dir_color,
        ..ListRow::default()
    }; 20];
    for (row, name) in rows.iter_mut().zip(names) {
        row.text = name;
    }
    let list = ListView {
        rows: &rows,
        breadcrumb: "/data/Music",
        ..ListView::default()
    };
    render_list(c, t, &list, 18, 960, 16, 142);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [n, path] = &args[..] else {
        return Err("bench FRAMES FRAMEBUF".into());
    };
    let n: u32 = n.parse()?;
    let file = std::fs::OpenOptions::new().write(true).open(path)?;
    let names: Vec<String> = (0..20)
        .map(|i| format!("A folder with a name, number {i}"))
        .collect();
    let (mut c, mut frame) = (Canvas::new(FRAME_W, FRAME_H), new_frame());
    let start = Instant::now();
    for seq in 1..=n {
        draw(&mut c, &names);
        encode(&c, &mut frame);
        // both halves, then the number, as Go
        file.write_all_at(&frame[..], 16)?;
        file.write_all_at(&frame[..], 16 + frame.len() as u64)?;
        file.write_all_at(&seq.to_le_bytes(), 12)?;
    }
    println!(
        "{n} frames, {:.3} ms each",
        start.elapsed().as_secs_f64() * 1000.0 / f64::from(n)
    );
    for l in std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
    {
        if l.starts_with("VmRSS") || l.starts_with("RssAnon") || l.starts_with("VmHWM") {
            println!("{}", l.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    Ok(())
}
