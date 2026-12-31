//! Describe meshes: mesh_info PATH...
use bf2042_explorer::{kinds, mesh::Mesh, store::Store, Error, Result};

fn main() -> Result<()> {
    let store = Store::open(&|_| {})?;
    for path in std::env::args().skip(1) {
        let file = store.find(&path, kinds::MESH).ok_or_else(|| Error::new(format!("no mesh {path}")))?;
        let mesh = Mesh::parse(&store.read(&store.index.entries[file])?)?;
        println!("== {path} skinned {} box {:?} {:?}", mesh.skinned, mesh.low, mesh.high);
        for (i, lod) in mesh.lods.iter().enumerate() {
            println!("  detail {i} chunk {}", bf2042_explorer::bytes::hex(&lod.chunk));
            for s in &lod.sections {
                let kinds: Vec<_> = s.elements.iter().map(|e| format!("{:x}:{:x}", e.usage, e.format)).collect();
                println!("    {:24} material {} tris {} verts {} bones {} | {}", s.name, s.material, s.triangles, s.vertices, s.bones.len(), kinds.join(" "));
            }
        }
    }
    Ok(())
}
