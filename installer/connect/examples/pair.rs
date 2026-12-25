//! Pairs this computer with a real Push, by hand. cargo run --example pair [HOST]
//! The key goes to target/pair-try. Take it off the Push again with: cargo run --example pair -- HOST remove
use push_connect::{Code, Error, HOST, Keys, Link, Pairing};
use std::io::{Write, stdin, stdout};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or(HOST.into());
    let remove = args.next().as_deref() == Some("remove");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pair-try");
    let keys = Keys::open(&dir, "installer-try")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let open = || runtime.block_on(Link::open(&host, 22, &keys));
    let first = match open() {
        Err(Error::NewKey { seen, first: true }) => {
            keys.trust(&seen)?;
            open()
        }
        other => other,
    };
    let link = match first {
        Err(Error::NotPaired) if !remove => {
            pair(&host, &keys)?;
            open()?
        }
        other => other?,
    };
    if remove {
        // the middle word of the line: only our key has it
        let public = keys.public()?;
        let body = public.split(' ').nth(1).unwrap();
        let file = "/data/settings/ssh/authorized_keys";
        let command = format!(
            "grep -vF '{body}' {file} >{file}.new; cat {file}.new >{file}; rm {file}.new; grep -cF '{body}' {file}"
        );
        let said = runtime.block_on(link.run(&command, b""))?;
        println!(
            "Lines with our key left: {}",
            String::from_utf8_lossy(&said.out).trim()
        );
        return Ok(());
    }
    let said =
        runtime.block_on(link.run("id -un; sed -n 's/^VERSION=//p' /etc/os-release", b""))?;
    println!(
        "SSH works: {}",
        String::from_utf8_lossy(&said.out)
            .trim()
            .replace('\n', ", ")
    );
    runtime.block_on(link.close());
    Ok(())
}

fn pair(host: &str, keys: &Keys) -> Result<(), Box<dyn std::error::Error>> {
    let mut pairing = Pairing::new(host);
    println!("Push found. Knows us: {}", pairing.allowed()?);
    pairing.ask()?;
    loop {
        print!("Code on the Push: ");
        stdout().flush()?;
        let mut code = String::new();
        if stdin().read_line(&mut code)? == 0 {
            return Err("no code".into());
        }
        match pairing.answer(&code)? {
            Code::Right => break,
            Code::Wrong(left) => println!("Wrong code. Tries left: {left:?}"),
            Code::Locked => return Err("The Push takes no more codes for now.".into()),
        }
    }
    println!("Now press Shift + Select + Settings on the Push.");
    match pairing.add_key(&keys.public()?)? {
        true => Ok(()),
        false => Err("The Push did not take the key.".into()),
    }
}
