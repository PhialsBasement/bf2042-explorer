//! Checks for objects made from a model and pictures, and put in a level.
use crate::store;
use bf2042_explorer::{bytes, ebx::{Ebx, Value}, ebx_write::Draft, kinds, mesh::Mesh, model::Model, overlay::{New, Overlay}, physics::{Physics, STOPS_BULLETS, STOPS_SOLDIERS}, scenery::{Level, Look, NewObject, Place, Source, Surface}, stack::Writer, texture::Texture};
use glam::{Mat3, Vec2, Vec3};
use image::{Rgba, RgbaImage};

const LEVEL: &str = "season01/game/levels/mp_ridge/breakthrough0";
const NAME: &str = "mods/test/pyramid";

fn pyramid() -> Model {
    let positions = vec![Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::Y];
    Model {
        normals: vec![Vec3::Y; positions.len()],
        uvs: vec![Vec2::ZERO; positions.len()],
        influences: vec![vec![(0, 1.0)]; positions.len()],
        positions,
        indices: vec![0, 1, 2, 0, 3, 1, 0, 2, 3, 1, 3, 2],
        joints: Vec::new(),
    }
}

fn number(file: &Ebx, object: &str, field: &str) -> u32 {
    let index = (0..file.len()).find(|&i| file.kind(i).is_some_and(|k| k.name == object)).unwrap();
    match file.object(index).fields.into_iter().find(|(name, _)| name == field).unwrap().1 {
        Value::Data { count, .. } => count,
        other => panic!("{field} is not a list: {other:?}"),
    }
}

#[test]
fn a_new_object_is_whole_and_leads_only_to_its_own_files_and_the_shader() {
    let Some(store) = store() else { return };
    let colour = RgbaImage::from_pixel(8, 8, Rgba([200, 10, 10, 80]));
    let looks = ["Stone", "Gold"].map(|name| Look { name: name.to_owned(), kind: Surface::Solid, colour: colour.clone(), normal: None, shine: None, glow: None }).into();
    let source = Source { levels: vec![vec![pyramid(), pyramid()]; 2], looks, for_soldiers: pyramid(), for_bullets: pyramid() };
    let object = NewObject::new(store, NAME, source).unwrap();
    let places = [Vec3::ZERO, Vec3::X * 50.0, Vec3::Z * 50.0].map(|at| Place { turn: Mat3::IDENTITY, at });
    let mut level = Level::open(store, LEVEL).unwrap();
    level.add(&object, &places).unwrap();
    // saved into an empty folder, so that no installed mod is touched
    let folder = tempfile::tempdir().unwrap();
    let output = Writer::at(folder.path());
    object.save(&output, LEVEL).unwrap();
    level.save(&output).unwrap();

    let own = |name: &str| std::fs::read(folder.path().join(format!("add/{LEVEL}.bundle/{NAME}{name}"))).unwrap();
    let assets = [".ebx", ".physics.ebx", "_mesh.ebx", "_stone_cs.ebx", "_stone_nm.ebx", "_gold_cs.ebx", "_gold_nm.ebx"].map(|name| Ebx::parse(&own(name)).unwrap());
    let ids: Vec<_> = assets.iter().map(|a| a.guid).collect();
    let lent: Vec<String> = assets.iter().flat_map(|a| a.imports()).filter(|(file, _)| !ids.contains(file)).map(|(file, _)| store.index.entries[store.by_guid(file, kinds::EBX).unwrap()].name().to_owned()).collect();
    assert_eq!(lent.iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>(), ["props_small", "ss_proppreset"]);

    let mesh = Mesh::parse(&own("_mesh.mesh")).unwrap();
    assert_eq!(mesh.name, format!("{NAME}_mesh"));
    assert_eq!(mesh.lods[0].sections.iter().map(|s| (s.name.as_str(), s.material)).collect::<Vec<_>>(), [("Stone", 0), ("Gold", 1), ("", 0)]);
    let texture = Texture::parse(&own("_gold_cs.texture")).unwrap();
    assert_eq!((texture.width, texture.height), (8, 8));
    let solid = Physics::parse(&own(".physics.physics")).unwrap();
    // filled pieces for soldiers, then one surface for bullets
    let pieces = solid.shape_count() - 1;
    assert!(pieces > 0 && (0..pieces).all(|i| solid.surface(i).unwrap() == STOPS_SOLDIERS));
    assert_eq!(solid.surface(pieces).unwrap(), STOPS_BULLETS);

    // the game finds a chunk by the hash of its owner's name
    let owner_of = |chunk: &[u8; 16]| {
        let id = bytes::hex(chunk);
        std::fs::read_to_string(folder.path().join(format!("add/{LEVEL}.bundle/chunks/{}/{id}.chunk.info", &id[..2]))).unwrap()
    };
    let hash = |name: &str| bytes::hex(&bytes::name_hash(&format!("{NAME}{name}")).to_le_bytes());
    // the near level is streamed, so only the map's table has it
    let (near, far) = (bytes::hex(&mesh.lods[0].chunk), &mesh.lods[1].chunk);
    assert!(folder.path().join(format!("loose/chunks/{}/{near}.chunk", &near[..2])).exists());
    assert_eq!(owner_of(far), hash("_mesh"));
    assert_eq!(owner_of(&texture.chunk), hash("_gold_cs"));

    // the level gained one member, and a box, material and shape per place
    let read = |path: &str, kind: &str| store.read(&store.index.entries[store.find(path, kind).unwrap()]).unwrap();
    let saved = |path: &str| std::fs::read(folder.path().join(path)).unwrap();
    let collision = format!("{LEVEL}/staticmodelgroup.physics");
    let (old, new) = (Ebx::parse(&read(LEVEL, kinds::EBX)).unwrap(), Ebx::parse(&saved(&format!("{LEVEL}.ebx"))).unwrap());
    let group = "StaticModelGroupEntityData";
    assert_eq!(number(&new, group, "MemberDatas"), number(&old, group, "MemberDatas") + 1);
    assert_eq!(number(&new, group, "PartBoundingBoxes"), number(&old, group, "PartBoundingBoxes") + 3);
    // the server sets up objects from the start of the list, and stops at the
    // first that has no parts
    let rows = Draft::parse(&saved(&format!("{LEVEL}.ebx"))).unwrap();
    let group_at = (0..rows.len()).find(|&i| rows.kind(i).is_some_and(|k| k.name == group)).unwrap();
    let (start, count) = rows.list(rows.field(group_at, "MemberDatas").unwrap()).unwrap();
    let (row_size, number_at, parts_at, mesh_at) = (192, 160, 164, 56);
    let word = |row: usize, at: usize| bytes::u32_le(rows.read(start + row * row_size + at, 4).unwrap(), 0).unwrap();
    let reached = (0..count).take_while(|&row| word(row, parts_at) > 0).count();
    let ours = (0..count).find(|&row| rows.imported(start + row * row_size + mesh_at).is_some_and(|(file, _)| file == ids[2])).unwrap();
    assert!(ours < reached, "the server must reach the new object: it is number {ours}, and the server stops at {reached}");
    assert!((0..count).all(|row| word(row, number_at) as usize == row), "every object is numbered by its place");
    // the game crashes when a row leads to anything but an entity
    let level_file = Draft::parse(&saved(&format!("{LEVEL}.ebx"))).unwrap();
    let blueprint = Draft::parse(&own(".ebx")).unwrap();
    let used = level_file.references().into_iter().filter_map(|at| level_file.imported(at)).find(|(file, _)| *file == blueprint.guid()).unwrap().1;
    let used = (0..blueprint.len()).find(|&i| blueprint.object_guid(i) == Some(used)).unwrap();
    assert_eq!(blueprint.kind(used).unwrap().name, "StaticModelEntityData");
    let (before, after) = (Physics::parse(&read(&collision, "physics")).unwrap(), Physics::parse(&saved(&format!("{collision}.physics"))).unwrap());
    assert_eq!(after.shape_count(), before.shape_count() + (pieces + 1) * places.len());
    let parts = Draft::parse(&saved(&format!("{collision}.ebx"))).unwrap();
    assert_eq!(parts.list(parts.at(0).unwrap() + 48).unwrap().1 as u32, number(&new, group, "PartBoundingBoxes"), "every part needs a material");
    let materials = Ebx::parse(&saved(&format!("{LEVEL}/meshvariationdb_win32.ebx"))).unwrap();
    assert!(materials.imports().iter().any(|(file, _)| *file == ids[2]), "the level must list the mesh's materials");
}

#[test]
fn a_new_file_for_a_bundle_that_is_not_there_is_an_error() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let mut overlay = Overlay::new(&store.archive, folder.path()).unwrap();
    overlay.add_file("no/such/bundle", New::Chunk([1; 16], 0), &[1, 2, 3]).unwrap();
    assert!(overlay.write(&store.archive).is_err());
}

/// All that is left of the level's scenery is ours, and its numbers fit that.
#[test]
fn an_object_can_be_a_levels_only_scenery() {
    let Some(store) = store() else { return };
    let look = Look { name: "Stone".to_owned(), kind: Surface::Solid, colour: RgbaImage::from_pixel(8, 8, Rgba([90, 90, 90, 80])), normal: None, shine: None, glow: None };
    let source = Source { levels: vec![vec![pyramid()]; 2], looks: vec![look], for_soldiers: pyramid(), for_bullets: pyramid() };
    let object = NewObject::new(store, NAME, source).unwrap();
    let place = Place { turn: Mat3::IDENTITY, at: Vec3::Y * 500.0 };
    let mut level = Level::open(store, LEVEL).unwrap();
    level.replace(&object, &[place]).unwrap();
    let folder = tempfile::tempdir().unwrap();
    level.save(&Writer::at(folder.path())).unwrap();

    let saved = |path: &str| std::fs::read(folder.path().join(path)).unwrap();
    let scenery = Ebx::parse(&saved(&format!("{LEVEL}.ebx"))).unwrap();
    for list in ["MemberDatas", "PartBoundingBoxes"] {
        assert_eq!(number(&scenery, "StaticModelGroupEntityData", list), 1, "{list}");
    }
    let solid = Physics::parse(&saved(&format!("{LEVEL}/staticmodelgroup.physics.physics"))).unwrap();
    assert!(solid.shape_count() > 0);
    for shape in 0..solid.shape_count() {
        assert_eq!(solid.part(shape).unwrap(), 0, "every shape belongs to the one part");
        assert!(solid.shape_bounds(shape).unwrap().low.y > 499.0, "and is where the object stands");
    }
}
