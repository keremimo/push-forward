//! Brings sign-ins of plugins to a Push, by hand. cargo run --example sign_in [HOST [PORT]]
//! With the key of the example "pair".
use push_connect::{Error, HOST, Keys, Link, MANAGER, SignIn, sign_ins};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or(HOST.into());
    let port = args.next().map_or(Ok(22), |port| port.parse())?;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/pair-try");
    let keys = Keys::open(&dir, "installer-try")?;
    println!("Our key: {}", keys.public()?);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let link = match Link::open(&host, port, &keys).await {
            Err(Error::NewKey { seen, first: true }) => {
                keys.trust(&seen)?;
                Link::open(&host, port, &keys).await?
            }
            other => other?,
        };
        let see = |now| match now {
            SignIn::None => println!("No plugin waits."),
            SignIn::Open { plugin, port } => println!("{plugin} waits on port {port}."),
            SignIn::Taken { plugin, port } => println!("{plugin}: port {port} is taken here."),
        };
        Ok(sign_ins(link, MANAGER, see).await?)
    })
}
