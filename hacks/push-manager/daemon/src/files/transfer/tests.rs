use super::*;
use crate::tests::go::Folder as Temp;
use std::fs;

/// A shelf, and a target that this form has made as `name`.
fn made(top: &Temp) -> (Shelf, Target) {
    let open = |name: &str| {
        let path = top.0.join(name);
        fs::create_dir(&path).unwrap();
        Folder::from(std::os::fd::OwnedFd::from(File::open(path).unwrap()))
    };
    let shelf = Shelf::on(open("shelf"));
    fs::write(top.0.join("name"), "ours").unwrap();
    let found = fs::metadata(top.0.join("name")).unwrap();
    let target = Target {
        only: None,
        hidden: shelf.name(),
        number: found.ino(),
        size: found.len(),
        folder: Rc::new(open("target")),
        name: "name".into(),
        there: false,
        safe: false,
    };
    fs::rename(top.0.join("name"), top.0.join("target/name")).unwrap();
    (shelf, target)
}

/// Text of all files in a folder.
fn texts(top: &Temp, folder: &str) -> Vec<String> {
    let all = fs::read_dir(top.0.join(folder)).unwrap();
    all.map(|e| fs::read_to_string(e.unwrap().path()).unwrap())
        .collect()
}

#[test]
fn only_our_own_file_is_taken_back() {
    let top = Temp::new();
    let (shelf, t) = made(&top);
    take_back(&shelf, &t);
    assert_eq!(texts(&top, "target"), [""; 0]);
    assert_eq!(texts(&top, "shelf"), ["ours"]);
    shelf.clear();
    assert_eq!(texts(&top, "shelf"), [""; 0]);
}

/// Another program has replaced ours, with as many bytes.
#[test]
fn the_file_of_another_program_keeps_its_name() {
    let top = Temp::new();
    let (shelf, t) = made(&top);
    fs::write(top.0.join("theirs"), "them").unwrap();
    fs::rename(top.0.join("theirs"), top.0.join("target/name")).unwrap();
    take_back(&shelf, &t);
    shelf.clear();
    assert_eq!(texts(&top, "target"), ["them"]);
    assert_eq!(texts(&top, "shelf"), [""; 0]);
}

/// Not on the way to the shelf, and not on the way back.
#[test]
fn what_is_there_by_now_is_not_replaced() {
    let top = Temp::new();
    let (shelf, t) = made(&top);
    let on_shelf = top.0.join("shelf").join(&t.hidden);
    fs::write(on_shelf, "them").unwrap();
    take_back(&shelf, &t);
    assert_eq!(texts(&top, "target"), ["ours"]);
    assert_eq!(texts(&top, "shelf"), ["them"]);
    assert_eq!(give_back(&shelf, &t), Err(Errno::EXIST));
    shelf.clear();
    assert_eq!(texts(&top, "target"), ["ours"]);
    assert_eq!(texts(&top, "shelf"), ["them"]);
}
