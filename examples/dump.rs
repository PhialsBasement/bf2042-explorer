//! Export files by path: dump OUT_FOLDER converted|raw|text KIND PATH...
use bf2042_explorer::{ebx::Ebx, export, store::Store, Error, Result};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, form, kind, paths @ ..] = args.as_slice() else {
        return Err(Error::new("usage: dump OUT_FOLDER converted|raw|text KIND PATH..."));
    };
    let store = Store::open(&|_| {})?;
    for path in paths {
        let file = store.find(path, kind).ok_or_else(|| Error::new(format!("no {kind} at {path}")))?;
        let entry = &store.index.entries[file];
        if form == "text" {
            // ids rather than names, to compare with the Python reader
            println!("===== {path}\n{}", Ebx::parse(&store.read(entry)?)?.to_text(&|_| None));
            continue;
        }
        let form = if form == "raw" { export::Form::Raw } else { export::Form::Converted };
        for file in export::save(&store, entry, out.as_ref(), form)? {
            println!("{}", file.display());
        }
    }
    Ok(())
}
