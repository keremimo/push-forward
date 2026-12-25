use super::*;

/// As Wine 9.21 wrote it after a program had stored all this.
const WROTE: &str = r##"WINE REGISTRY Version 2
;; All keys relative to \\User\\S-1-5-21-0-0-0-1000

#arch=win64

[Control Panel\\Desktop] 1
"LogPixels"=dword:000000c0

[Software\\M\xfcller \[x\]\\Pl"ug] 1798156267
#time=1dd9401a4ed8be0
@="def"
"bin"=hex:00,01,02,\
  03,04
"exp"=str(2):"%A%\\b"
"multi"=str(7):"a\0b\0"
"n\\a\"me"=dword:00000007
"none"=hex(0):
"q"=hex(b):00,01,02,03,04,05,06,07
"serial"="AB\\C-\"1\"\n\xe9\x4e00f"

[Software\\Microsoft\\Windows\\CurrentVersion\\Fonts] 1
"MS Sans Serif"="sseriff.fon"

[Software\\Wine\\Fonts] 1
"LogPixels"=dword:000000c0

[Software\\Wow6432Node\\Microsoft\\X] 1
"a"="b"
"##;

fn read(text: &str) -> Keys {
    Keys::read(text.as_bytes())
}

#[test]
fn only_what_a_plugin_stored() {
    let all = read(WROTE);
    assert_eq!(all.0.len(), 1);
    assert_eq!(all.0.values().next().unwrap().values.len(), 8);
    assert_eq!(all.since(&all), Keys::default());
    assert_eq!(read(&all.text()), all); // Wine reads it again
    let old =
        read("[Software\\\\A] 1\n\"x\"=\"1\"\n\"y\"=\"1\"\n\"z\"=\"1\"\n\n[Software\\\\Gone] 1\n");
    let new = read("[software\\\\a] 2\n\"X\"=\"2\"\n\"y\"=\"1\"\n\n[Software\\\\Empty] 1\n");
    let more = new.since(&old);
    assert_eq!(
        more,
        read("[software\\\\a] 2\n\"X\"=\"2\"\n\n[Software\\\\Empty] 1\n")
    );
    let mut all = old.clone();
    all.add(more);
    let want = "[Software\\\\A] 1\n\"X\"=\"2\"\n\"y\"=\"1\"\n\"z\"=\"1\"\n[Software\\\\Gone] 1\n[Software\\\\Empty] 1\n";
    let values = |keys: &Keys| -> Vec<_> { keys.0.values().map(|k| k.values.clone()).collect() };
    assert_eq!(values(&all), values(&read(want)));
}

#[test]
fn what_reg_gets() {
    let both = [
        read(WROTE),
        read("[Software\\\\M] 1\n\"s\"=\"\"\n\"a\\nb\"=\"\"\n"),
    ];
    let file = reg_file(&both);
    let file: Vec<_> = file
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let want = [
        "\u{feff}Windows Registry Editor Version 5.00",
        "",
        "[HKEY_CURRENT_USER\\Software\\Müller [x]\\Pl\"ug]",
        "\"bin\"=hex:00,01,02,03,04",
        "\"exp\"=hex(2):25,00,41,00,25,00,5c,00,62,00,00,00",
        "\"multi\"=hex(7):61,00,00,00,62,00,00,00,00,00",
        "\"n\\\\a\\\"me\"=dword:00000007",
        "\"none\"=hex(0):",
        "\"q\"=hex(b):00,01,02,03,04,05,06,07",
        "\"serial\"=hex(1):41,00,42,00,5c,00,43,00,2d,00,22,00,31,00,22,00,0a,00,e9,00,00,4e,66,00,00,00",
        "@=hex(1):64,00,65,00,66,00,00,00",
        "",
        "[HKEY_LOCAL_MACHINE\\Software\\M]",
        "\"s\"=hex(1):00,00",
        "",
    ];
    assert_eq!(String::from_utf16(&file).unwrap(), want.join("\r\n"));
}

/// User ableton can write anything there.
#[test]
fn odd_text_is_no_trouble() {
    for text in [
        "[",
        "[Software\\\\A",
        "[Software\\\\A\\",
        "[Software\\\\A]\n\"",
        "[Software\\\\A]\n\"a",
        "[Software\\\\A]\n\"a\"=hex:\\",
        "[Software\\\\A]\n\"a\"=\"\\",
        "[Software\\\\A]\n@",
        "[Software\\\\A]\n\"a\"=str(\n\"b\"=hex(\n\"c\"=str(2):\"\n\"d\"=dword:x\n",
        "[Software\\\\A]\n\"é\"=\"é\"",
        "[Software\\\\é]\n\"a\"=\"b\"",
        "[Software\\\\A]\n\"a\"=\"b\" [HKEY_X]",
        "[Software\\\\]\n\"a\"=\"b\"",
    ] {
        let keys = read(text);
        assert_eq!(read(&keys.text()), keys, "{text}");
        let file = reg_file(&[keys, Keys::default()]);
        let file: Vec<_> = file
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let file = String::from_utf16(&file).unwrap();
        assert!(
            !file.contains("=\"") && !file.contains("HKEY_X"),
            "{text}: {file}"
        );
    }
    assert_eq!(Keys::read(b"\xff\xfe[\0\n\"\xff\"="), Keys::default());
}
