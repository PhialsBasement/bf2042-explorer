//! List files matching a search: find KIND|any WORDS...
use bf2042_explorer::{store::Store, texture::Texture, kinds, Result};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let store = Store::open(&|_| {})?;
    let (kind, words) = args.split_first().map(|(k, w)| (k.as_str(), w.join(" "))).unwrap_or(("any", String::new()));
    for file in store.search(&words, (kind != "any").then_some(kind)) {
        let entry = &store.index.entries[file];
        let mut facts = store.class(entry).to_owned();
        if store.kind(entry) == kinds::TEXTURE {
            facts = Texture::parse(&store.read(entry)?)
                .map(|t| format!("{}x{} x{} {}", t.width, t.height, t.slices, t.format_name()))
                .unwrap_or_default();
        }
        println!("{} | {} | {facts}", entry.path, store.kind(entry));
    }
    Ok(())
}
