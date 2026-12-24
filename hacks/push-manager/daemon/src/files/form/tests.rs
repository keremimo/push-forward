use super::*;

const KIND: &[u8] = b"multipart/form-data; boundary=xXx";

/// Files and fields with their data, however it is cut.
fn read(body: &[u8], piece: usize) -> Result<Vec<(char, String, String)>, &'static str> {
    let mut form = Form::new(KIND)?;
    let mut pieces = Vec::new();
    for part in body.chunks(piece) {
        form.read(Bytes::copy_from_slice(part), &mut pieces)?;
    }
    form.end()?;
    let text = |b: &[u8]| b.escape_ascii().to_string();
    let (mut out, mut ended) = (Vec::new(), true);
    for p in pieces {
        match p {
            Piece::File(name) => out.push(('F', text(&name), String::new())),
            Piece::Field(name) => out.push(('f', text(&name), String::new())),
            Piece::Data(data) => {
                assert!(!data.is_empty() && !ended);
                out.last_mut().unwrap().2 += &text(&data);
            }
            Piece::End => assert!(!ended),
        }
        ended = false;
    }
    Ok(out)
}

/// The same for each size of the pieces.
#[track_caller]
fn all(body: &[u8]) -> Result<Vec<(char, String, String)>, &'static str> {
    let whole = read(body, usize::MAX);
    for piece in 1..body.len().min(90) {
        assert_eq!(read(body, piece), whole, "pieces of {piece}");
    }
    whole
}

fn one(c: char, name: &str, data: &str) -> (char, String, String) {
    (c, name.into(), data.into())
}

const FILE: &str = "--xXx\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: x/y\r\n\r\n";

#[test]
fn files_and_fields() {
    let body = format!(
        "{FILE}one\r\n--xX\r\n--xXxx\r\n--xXx-\r\n\r\n--xXx\r\ncontent-disposition: form-data; name=relativePath\r\n\r\nSet/a.wav\r\n{FILE}\r\n--xXx--\r\nafter"
    );
    let want = vec![
        one('F', "a.wav", "one\\r\\n--xX\\r\\n--xXxx\\r\\n--xXx-\\r\\n"),
        one('f', "relativePath", "Set/a.wav"),
        one('F', "a.wav", ""),
    ];
    assert_eq!(all(body.as_bytes()).unwrap(), want);
}

#[test]
fn what_go_takes_too() {
    let good = Ok(vec![one('F', "a.wav", "x")]);
    let body = format!("{FILE}x\r\n--xXx--\r\n");
    assert_eq!(all(body.as_bytes()), good);
    assert_eq!(
        all(format!("before\r\n--xXy\r\n{body}after").as_bytes()),
        good
    );
    assert_eq!(all(body.replace("\r\n", "\n").as_bytes()), good);
    assert_eq!(all(format!("{FILE}x\r\n--xXx--").as_bytes()), good); // no line end
    assert_eq!(
        all(body.replace("--xXx\r\n", "--xXx \t\r\n").as_bytes()),
        good
    );
    assert_eq!(
        all(body
            .replace("form-data;", "form-data; x=1 ;\r\n ")
            .as_bytes()),
        good
    );
    // empty, without the line end before the boundary
    assert_eq!(
        all(format!("{FILE}--xXx--\r\n").as_bytes()),
        Ok(vec![one('F', "a.wav", "")])
    );
    assert_eq!(all(b"--xXx--\r\n"), Ok(vec![]));
    // parts without a name are left out
    let none = body.replace("name=\"file\"; ", "");
    assert_eq!(all(none.as_bytes()), Ok(vec![]));
    assert_eq!(
        all(body.replace("form-data", "attachment").as_bytes()),
        Ok(vec![])
    );
}

#[test]
fn broken_forms() {
    let body = format!("{FILE}x\r\n--xXx--\r\n");
    for n in (0..body.len() - 2).filter(|n| *n != body.len() - 2) {
        assert!(all(&body.as_bytes()[..n]).is_err(), "cut at {n}");
    }
    assert!(all(b"").is_err());
    assert!(all(body.replace("Content-Type:", "Content-Type").as_bytes()).is_err());
    assert!(all(body.replace("a.wav", "a\0.wav").as_bytes()).is_err());
    let long = format!("--xXx\r\nA: {}\r\n\r\n", "x".repeat(HEAD));
    assert!(read(long.as_bytes(), 1000).is_err());
    let field = "--xXx\r\nContent-Disposition: form-data; name=a\r\n\r\n\r\n";
    let many = |n| format!("{}--xXx--", field.repeat(n));
    assert_eq!(read(many(1000).as_bytes(), 4096).unwrap().len(), 1000);
    assert!(read(many(1001).as_bytes(), 4096).is_err());
    for kind in [
        "",
        "multipart/form-data",
        "text/plain; boundary=x",
        "multipart/form-data; boundary",
    ] {
        assert!(Form::new(kind.as_bytes()).is_err(), "{kind}");
    }
    assert!(Form::new(b"Multipart/Form-Data; Boundary=\"a b\"").is_ok());
}

#[test]
fn names() {
    let name = |text: &str| {
        let (_, values) = parameters(format!("form-data; name=f; {text}").as_bytes())?;
        value(&values, b"filename").map(|v| v.escape_ascii().to_string())
    };
    for (text, want) in [
        (r#"filename="a b.wav""#, Some("a b.wav")),
        (r"filename=plain.wav", Some("plain.wav")),
        (r#"filename="C:\sounds\x.wav""#, Some(r"C:\\sounds\\x.wav")),
        (
            r#"filename="say \"hi\"\\.wav""#,
            Some(r#"say \"hi\"\\.wav"#),
        ),
        ("filename=\"\u{e4}\"", Some(r"\xc3\xa4")),
        ("filename=\"a\tb;c\"", Some(r"a\tb;c")),
        ("filename*=UTF-8''st%C3%A4r.wav", Some(r"st\xc3\xa4r.wav")),
        (
            "filename*=UTF-8''new.wav; filename=old.wav",
            Some("new.wav"),
        ),
        ("filename*=UTF-8''%zz; filename=old.wav", Some("old.wav")),
        ("filename*=koi8'x'y", None),
        ("filename=\"open", None),
        ("filename=a; filename=b", None),
        ("filename=", None),
    ] {
        let got = name(text).map(|n| n.replace("\\\"", "\""));
        assert_eq!(got, want.map(|w| w.replace("\\\"", "\"")), "{text}");
    }
}
