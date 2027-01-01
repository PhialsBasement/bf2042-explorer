//! Checks for the kinds of surface: that the game has a compiled shader for
//! every pass of what we write, and that it is written as the game's own is.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::store;
use bf2042_explorer::{bytes, ebx_write::Draft, kinds, material::{self, Look, Surface}, mesh::{Mesh, Section}, mesh_new::{self, Level, Part}, model::Model, scenery::{self, NewObject, Place, Source}, stack::Writer, store::Store};
use glam::{Mat3, Vec2, Vec3};
use image::{Rgba, RgbaImage};

const LEVEL: &str = "season01/game/levels/mp_ridge/breakthrough0";
const SHADER_TABLE: &str = "season01/game/levels/mp_ridge/mp_ridge/shaderdb";
const NAME: &str = "mods/test/allkinds";
/// How see-through the pictures of things with holes are, from 0 to 255.
const OPACITY: u8 = 100;
/// The lists of a level of detail, in the order of the file.
const LISTS: [&str; 5] = ["opaque", "see-through", "decals", "near shadow", "far shadow"];

fn read(store: &Store, path: &str, kind: &str) -> Vec<u8> {
    store.read(&store.index.entries[store.find(path, kind).unwrap()]).unwrap()
}

fn word(raw: &[u8], at: usize) -> usize {
    u32::from_le_bytes(raw.get(at..at + 4).map_or([0; 4], |word| word.try_into().unwrap())) as usize
}

/// A square that faces up, one metre wide, with the whole picture on it.
fn square() -> Model {
    let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
    Model {
        positions: corners.map(|corner| Vec3::new(corner.x, 0.0, corner.y)).to_vec(),
        normals: vec![Vec3::Y; corners.len()],
        uvs: corners.to_vec(),
        influences: vec![vec![(0, 1.0)]; corners.len()],
        indices: vec![0, 2, 1, 0, 3, 2],
        joints: Vec::new(),
    }
}

fn look(kind: Surface) -> Look {
    let mut colour = RgbaImage::from_pixel(8, 8, Rgba([200, 90, 30, OPACITY]));
    if kind == Surface::GlowWithHoles {
        colour.put_pixel(7, 7, Rgba([0; 4]));
    }
    // a converter only says that it glows
    let said = if kind == Surface::GlowWithHoles { Surface::Glow } else { kind };
    Look { name: format!("{kind:?}"), kind: said, colour, normal: None, shine: None, glow: None }
}

// how the game draws something: its own numbers
const FORWARD: u32 = 0;
const DEPTH: u32 = 2;
pub(crate) const DEFERRED: u32 = 3;
const NO_BONES: u32 = 0;
/// Where a shader's key has the weather.
const WEATHER: u32 = 0xff00;
/// How all scenery is placed.
const MESH_RENDERER: u32 = 11;

/// One compiled shader of the level's table: what it is for, and the format
/// of each stream of vertices that it reads.
pub(crate) struct Compiled {
    pub(crate) way: u32,
    pub(crate) mode: u32,
    /// The weather that it is for, without what single objects change.
    pub(crate) weather: u32,
    bones: u32,
    placed: u32,
    is_plain: bool,
    formats: Option<Vec<u8>>,
}

pub(crate) fn shader_table(raw: &[u8]) -> Vec<Compiled> {
    const SOLUTION: usize = 0x110;
    const KEY: usize = 32;
    const VERTEX_SHADER: usize = 0x18;
    const DECLARATION: usize = 0x44;
    const MOST_ELEMENTS: usize = 16;
    // solutions and their keys both start with the same count, and behind them
    // are declarations of a few elements each
    let solutions = (0..raw.len()).find(|&at| {
        let count = word(raw, at);
        let keys = at + 4 + count.saturating_mul(SOLUTION);
        let declarations = keys + 4 + count.saturating_mul(KEY);
        count > 1000 && declarations + 4 < raw.len() && word(raw, keys) == count && {
            let many = word(raw, declarations);
            let end = declarations.saturating_add(many.saturating_mul(DECLARATION));
            many > 0 && end < raw.len() && (0..many).all(|i| (1..=MOST_ELEMENTS).contains(&word(raw, declarations + 4 + i * DECLARATION)))
        }
    }).expect("the table of solutions");
    let count = word(raw, solutions);
    let keys = solutions + 4 + count * SOLUTION + 4;
    let declarations = keys + count * KEY;
    let numbers = declarations + 4 + word(raw, declarations) * DECLARATION + 4;
    (0..count).map(|i| {
        let key = |at: usize| word(raw, keys + i * KEY + at) as u32;
        let state = key(16);
        let shader = word(raw, solutions + 4 + i * SOLUTION + VERTEX_SHADER);
        let formats = (shader != u32::MAX as usize).then(|| {
            let declaration = declarations + 4 + word(raw, numbers + 4 * shader) * DECLARATION;
            // format, whether it is for each copy, offset, stream
            let rows = (0..word(raw, declaration)).map(|k| &raw[declaration + 4 + 4 * k..][..4]);
            rows.map(|row| if row[1..3] == [0, 0] { row[0] } else { u8::MAX }).collect()
        });
        Compiled { way: key(0), mode: state >> 9 & 31, weather: key(24) & WEATHER, bones: state >> 14 & 15, placed: state >> 18 & 15, is_plain: key(4) == 0 && key(8) == 0, formats }
    }).collect()
}

/// The numbers in each list of a level of detail.
fn lists(raw: &[u8], level: usize) -> [Vec<u8>; 5] {
    let lod = bytes::u64_le(raw, 0x20 + 8 * level).unwrap() as usize;
    std::array::from_fn(|i| {
        let at = bytes::u64_le(raw, lod + 0x18 + 12 * i).unwrap() as usize;
        raw[at..at + word(raw, lod + 0x14 + 12 * i)].to_vec()
    })
}

fn formats(section: &Section) -> Vec<u8> {
    section.elements.iter().map(|element| element.format).collect()
}

fn all_kinds(levels: usize) -> Source {
    Source {
        levels: vec![vec![square(); Surface::ALL.len()]; levels],
        looks: Surface::ALL.map(look).into(),
        for_soldiers: pyramid(),
        for_bullets: pyramid(),
    }
}

fn pyramid() -> Model {
    let positions = vec![Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::Y];
    Model { normals: vec![Vec3::Y; 4], uvs: vec![Vec2::ZERO; 4], influences: vec![vec![(0, 1.0)]; 4], positions, indices: vec![0, 1, 2, 0, 3, 1, 0, 2, 3, 1, 3, 2], joints: Vec::new() }
}

/// Save an object with all kinds, and a level that has it.
fn saved(store: &Store, folder: &Path) {
    let object = NewObject::new(store, NAME, all_kinds(2)).unwrap();
    let output = Writer::at(folder);
    object.save(&output, LEVEL).unwrap();
    let mut level = scenery::Level::open(store, LEVEL).unwrap();
    level.add(&object, &[Place { turn: Mat3::IDENTITY, at: Vec3::ZERO }]).unwrap();
    level.save(&output).unwrap();
}

fn own(folder: &Path, name: &str) -> Vec<u8> {
    std::fs::read(folder.join(format!("add/{LEVEL}.bundle/{NAME}{name}"))).unwrap()
}

#[test]
fn every_pass_of_every_section_has_a_compiled_shader_in_the_levels_table() {
    let Some(store) = store() else { return };
    let table = shader_table(&read(store, SHADER_TABLE, "shader database"));
    let folder = tempfile::tempdir().unwrap();
    saved(store, folder.path());
    let raw = own(folder.path(), "_mesh.mesh");
    let mesh = Mesh::parse(&raw).unwrap();
    let mode_of = [DEFERRED, FORWARD, DEFERRED, DEPTH, DEPTH];
    let mut checked = 0;
    for (level, lod) in mesh.lods.iter().enumerate() {
        for (list, sections) in lists(&raw, level).iter().enumerate() {
            for section in sections.iter().map(|&i| &lod.sections[i as usize]) {
                let kind = Surface::ALL[section.material as usize];
                let has_it = table.iter().any(|one| {
                    one.way == kind.way().number && one.mode == mode_of[list] && one.bones == NO_BONES && one.placed == MESH_RENDERER && one.is_plain
                        && one.formats.as_ref() == Some(&formats(section))
                });
                assert!(has_it, "{kind:?} has no shader for the {} pass with vertices {:x?}", LISTS[list], formats(section));
                checked += 1;
            }
        }
    }
    // seven parts are seen; the solids' one shadow and the three with holes are in two lists each
    let (seen, shadows, levels) = (7, 4 * 2, 2);
    assert_eq!(checked, (seen + shadows) * levels);
}

/// What tells how a section is drawn: its vertices, its flags and its lists.
fn drawn(raw: &[u8], lists: &[Vec<u8>; 5], number: usize, section: &Section) -> String {
    let vertices: Vec<String> = section.elements.iter().map(|e| format!("{:x}:{:x}", e.usage, e.format)).collect();
    let inside: Vec<&str> = (0..LISTS.len()).filter(|&i| lists[i].contains(&(number as u8))).map(|i| LISTS[i]).collect();
    format!("{} flags {} in {}", vertices.join(" "), bytes::hex(&raw[section.at() + 0x1a..][..2]), inside.join(", "))
}

#[test]
fn every_section_is_drawn_as_the_games_own_of_that_way_are() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    saved(store, folder.path());
    let raw = own(folder.path(), "_mesh.mesh");
    let mesh = Mesh::parse(&raw).unwrap();
    let mut stock: BTreeSet<(u32, String)> = BTreeSet::new();
    let databases = store.index.entries.iter().filter(|e| store.class(e) == "MeshVariationDatabase" && e.path.contains("/levels/") && e.path.ends_with("/meshvariationdb_win32"));
    let wanted: BTreeMap<[u8; 4], u32> = Surface::ALL.iter().map(|kind| (kind.way().number.to_le_bytes(), kind.way().number)).collect();
    let mut seen = BTreeSet::new();
    for entry in databases {
        let file = Draft::parse(&store.read(entry).unwrap()).unwrap();
        let (start, count) = file.list(file.field(0, "Entries").unwrap()).unwrap();
        for row in (0..count).map(|row| start + 32 * row) {
            let Ok((materials, _)) = file.list(row) else { continue };
            let Some(path) = file.imported(row + 8).and_then(|(mesh, _)| store.path_of(&mesh)) else { continue };
            let way = |material: u16| file.read(materials + 40 * material as usize + 32, 4).ok().and_then(|number| wanted.get(number)).copied();
            let count = file.list(row).unwrap().1 as u16;
            if !(0..count).any(|i| way(i).is_some()) || !seen.insert(path.clone()) { continue }
            let Some(mesh_file) = store.find(&path, kinds::MESH) else { continue };
            let raw = store.read(&store.index.entries[mesh_file]).unwrap();
            let Ok(mesh) = Mesh::parse(&raw) else { continue };
            for (level, lod) in mesh.lods.iter().enumerate() {
                let lists = lists(&raw, level);
                for (i, section) in lod.sections.iter().enumerate().filter(|(_, s)| s.material < count) {
                    if let Some(way) = way(section.material) { stock.insert((way, drawn(&raw, &lists, i, section))); }
                }
            }
        }
    }
    let lists = lists(&raw, 0);
    for (i, section) in mesh.lods[0].sections.iter().enumerate() {
        let kind = Surface::ALL[section.material as usize];
        let ours = drawn(&raw, &lists, i, section);
        println!("{kind:?}: {ours}");
        assert!(stock.contains(&(kind.way().number, ours.clone())), "no mesh of the game's with the way of {kind:?} has: {ours}");
    }
}

/// How each list of a material is described: its hash, flags, row type.
fn described(file: &Draft, material: usize) -> BTreeMap<usize, String> {
    let lists = [24, 40, 48].into_iter().filter_map(|at| {
        let (start, count) = file.list(material + at).ok()?;
        let (_, about) = file.list_description(start).filter(|_| count > 0)?;
        let kind = file.type_at(u16::from_le_bytes([about[6], about[7]]) as usize)?;
        Some((at, format!("{} {} {:08x}", bytes::hex(&about[..6]), bytes::hex(&kind.0), kind.1)))
    });
    lists.collect()
}

#[test]
fn a_levels_row_for_each_kind_is_described_as_the_games_own() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    saved(store, folder.path());
    let ours = Draft::parse(&std::fs::read(folder.path().join(format!("{LEVEL}/meshvariationdb_win32.ebx"))).unwrap()).unwrap();
    let mesh = Draft::parse(&own(folder.path(), "_mesh.ebx")).unwrap();
    let (start, count) = ours.list(ours.field(0, "Entries").unwrap()).unwrap();
    let row = (0..count).map(|row| start + 32 * row).find(|&row| ours.imported(row + 8).is_some_and(|(file, _)| file == mesh.guid())).unwrap();
    let (materials, count) = ours.list(row).unwrap();
    assert_eq!(count, Surface::ALL.len());

    // the same lists, as any file of the game has them
    let mut stock: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let whole = Draft::parse(&read(store, "season01/game/levels/mp_ridge/mp_ridge/meshvariationdb_win32", kinds::EBX)).unwrap();
    let variations = (0..whole.len()).filter(|&i| whole.kind(i).is_some_and(|kind| kind.name == "MeshMaterialVariation"));
    variations.flat_map(|i| described(&whole, whole.at(i).unwrap())).for_each(|(at, about)| { stock.entry(at).or_default().insert(about); });
    for (i, kind) in Surface::ALL.into_iter().enumerate() {
        let at = materials + 40 * i;
        let variation = ours.target(at + 8).unwrap();
        let (shader, _) = ours.imported(variation + 32).unwrap();
        assert_eq!(store.path_of(&shader).unwrap(), kind.way().shader);
        assert_eq!(ours.read(at + 16, 16).unwrap(), shader, "the row has its shader's id");
        assert_eq!(ours.read(at + 32, 4).unwrap(), kind.way().number.to_le_bytes());
        for (list, about) in described(&ours, variation) {
            assert!(stock[&list].contains(&about), "{kind:?}: list +{list} is {about}, and the game has {:?}", stock[&list]);
        }
    }
}

#[test]
fn a_kinds_way_is_one_that_the_maps_lists_have_with_that_shader() {
    let Some(store) = store() else { return };
    let mut ways = BTreeSet::new();
    for world in ["mp_ridge", "gameplay", "conquestsmall0"] {
        let file = Draft::parse(&read(store, &format!("season01/game/levels/mp_ridge/{world}/meshvariationdb_win32"), kinds::EBX)).unwrap();
        let (start, count) = file.list(file.field(0, "Entries").unwrap()).unwrap();
        for row in (0..count).map(|row| start + 32 * row) {
            let Ok((materials, count)) = file.list(row) else { continue };
            ways.extend((0..count).map(|i| file.read(materials + 40 * i + 16, 20).unwrap().to_vec()));
        }
    }
    // the game has neon letters of this way on other maps; the level's shader table has it too
    for kind in Surface::ALL.into_iter().filter(|kind| *kind != Surface::GlowWithHoles) {
        let shader = store.index.entries[store.find(kind.way().shader, kinds::EBX).unwrap()].guid.unwrap();
        assert!(ways.contains(&[&shader[..], &kind.way().number.to_le_bytes()].concat()), "{kind:?}");
    }
}

fn painted(look: &Look, parameter: &str) -> [u8; 4] {
    look.paint().iter().find(|one| one.parameter == parameter).unwrap().image.get_pixel(0, 0).0
}

#[test]
fn a_fences_holes_are_in_its_normal_picture_and_a_leafs_in_its_colour() {
    let opacity = OPACITY;
    assert_eq!(painted(&look(Surface::Cutout), "_Normal")[3], opacity);
    assert_eq!(painted(&look(Surface::GlowWithHoles), "_Normal")[3], opacity);
    assert_eq!(painted(&look(Surface::Leaves), "_BaseColor")[3], opacity);
    assert_eq!(painted(&look(Surface::Decal), "BaseColor")[3], opacity);
    assert_eq!(painted(&look(Surface::Glass), "GlassTexture")[3], opacity);
}

#[test]
fn nothing_is_a_mirror_or_metal() {
    let mirror = 200;
    for shine in [None, Some(0), Some(128), Some(255)] {
        let with_shine = |kind| Look { shine: shine.map(|grey| RgbaImage::from_pixel(2, 2, Rgba([grey, grey, grey, 255]))), ..look(kind) };
        let smoothness = [
            painted(&with_shine(Surface::Solid), "_BaseColor")[3], painted(&with_shine(Surface::Cutout), "_BaseColor")[3], painted(&with_shine(Surface::Glow), "_BaseColor")[3],
            painted(&with_shine(Surface::Leaves), "_Normal")[3], painted(&with_shine(Surface::Decal), "Normal")[3], painted(&with_shine(Surface::Glass), "GlassTexture")[2],
        ];
        assert!(smoothness.iter().all(|smooth| *smooth < mirror), "shine {shine:?}: {smoothness:?}");
        let metal = [Surface::Solid, Surface::Cutout, Surface::Glow].map(|kind| painted(&with_shine(kind), "_Normal")[2]);
        assert_eq!(metal, [0; 3]);
    }
}

#[test]
fn bumps_point_up_the_picture_as_in_the_game() {
    let down = Rgba([128, 200, 255, 255]);
    let bumpy = Look { normal: Some(RgbaImage::from_pixel(4, 4, down)), ..look(Surface::Solid) };
    assert_eq!(painted(&bumpy, "_Normal")[..2], [128, 255 - 200]);
    assert_eq!(painted(&look(Surface::Solid), "_Normal")[..2], [128, 128], "flat without bumps");
}

#[test]
fn a_level_can_have_fewer_looks_and_large_ones_get_larger_indices() {
    let (near, far) = (square(), square());
    let points = 70_000;
    let many = Model {
        positions: (0..points).map(|i| Vec3::X * (i % 100) as f32).collect(),
        normals: vec![Vec3::Y; points],
        uvs: vec![Vec2::ZERO; points],
        influences: vec![vec![(0, 1.0)]; points],
        indices: vec![0, 1, points as u32 - 1],
        joints: Vec::new(),
    };
    let part = |surface, material, model| Part { name: "Part", surface, material, model };
    let levels = [
        Level { parts: vec![part(Surface::Solid, 0, &many), part(Surface::Glass, 1, &near)] },
        Level { parts: vec![part(Surface::Glass, 1, &far)] },
    ];
    let built = mesh_new::build("a/b", &levels, &[[1; 16], [2; 16]]).unwrap();
    let mesh = Mesh::parse(&built.file).unwrap();
    let shapes: Vec<_> = mesh.lods.iter().zip(&built.chunks).map(|(lod, (_, data))| lod.shapes_in(data).unwrap()).collect();
    assert_eq!(shapes[0][0].indices, many.indices, "a number past 65,535 is kept");
    assert_eq!(shapes[1].iter().map(|shape| shape.material).collect::<Vec<_>>(), [1], "the far level only has the glass");
    assert_eq!(mesh.lods[1].sections.len(), 1, "glass casts no shadow");
}

#[test]
fn a_damaged_model_is_an_error() {
    let damaged: [fn(&mut Model); 4] = [
        |model| model.indices[0] = 99,
        |model| model.positions[0].x = f32::NAN,
        |model| { model.uvs.pop(); },
        |model| model.indices.clear(),
    ];
    for (number, damage) in damaged.into_iter().enumerate() {
        let mut model = square();
        damage(&mut model);
        let level = Level { parts: vec![Part { name: "Part", surface: Surface::Solid, material: 0, model: &model }] };
        assert!(mesh_new::build("a/b", &[level], &[[1; 16]]).is_err(), "damage {number}");
    }
    assert!(Surface::named("marble").is_err());
}

#[test]
fn things_are_drawn_as_far_as_the_games_own_of_their_size() {
    let Some(store) = store() else { return };
    for (metres, group) in [(0.4, "props_tiny"), (2.0, "props_small"), (6.0, "props_medium"), (16.0, "props_large"), (60.0, "architecture_large")] {
        assert!(material::lod_group(metres).ends_with(group), "{metres} m");
        assert!(store.find(material::lod_group(metres), kinds::EBX).is_some());
    }
}

#[test]
fn light_has_holes_only_where_its_picture_has_some() {
    assert_eq!(look(Surface::Glow).surface(), Surface::Glow);
    assert_eq!(look(Surface::GlowWithHoles).surface(), Surface::GlowWithHoles);
    let unseen = RgbaImage::from_pixel(8, 8, Rgba([255, 255, 255, 0]));
    assert_eq!(Look { colour: unseen, ..look(Surface::Glow) }.surface(), Surface::Glow, "a picture that is all hole would leave nothing");
}
