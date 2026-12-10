use std::io::{self, Error, ErrorKind};
use std::path::Path;

use risq_store::Store;

fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [directory, command, operands @ ..] = args.as_slice() else {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "usage: risq-store DIRECTORY get|put|delete|scan|flush|compact [args]",
        ));
    };
    let mut store = Store::open(Path::new(directory))?;
    match (command.as_str(), operands) {
        ("get", [key]) => match store.get(store.snapshot(), key.as_bytes())? {
            Some(value) => println!("{}", String::from_utf8_lossy(&value)),
            None => println!("(missing)"),
        },
        ("put", [key, value]) => {
            let mut tx = store.begin();
            tx.put(key.as_bytes(), value.as_bytes())?;
            store.commit(tx)?;
        }
        ("delete", [key]) => {
            let mut tx = store.begin();
            tx.delete(key.as_bytes())?;
            store.commit(tx)?;
        }
        ("scan", [start, end]) => {
            for (key, value) in store.scan(store.snapshot(), start.as_bytes(), end.as_bytes())? {
                println!(
                    "{}\t{}",
                    String::from_utf8_lossy(&key),
                    String::from_utf8_lossy(&value)
                );
            }
        }
        ("flush", []) => store.flush()?,
        ("compact", []) => store.compact()?,
        _ => {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid command or arguments",
            ));
        }
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("risq-store: {error}");
        std::process::exit(2);
    }
}
