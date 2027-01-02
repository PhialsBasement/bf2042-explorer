//! Soldiers of a faction's own, made from models.
//!
//! The game finds a soldier by a character file, which names a
//! small bundle for each part that is seen: the body, the head,
//! and the arms that players see of themselves. Ours are laid
//! out like those of one of its soldiers, with new geometry,
//! pictures, names and ids.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use image::{Rgba, RgbaImage};
use rayon::prelude::*;

use super::plan;
use super::teams::{copy_of, main_of, text_row, Replaced};
use super::{id_of, inside, is_a, Files, FOLDER, LIKE, POINTER_SIZE};
use crate::archive::{Guid, Toc};
use crate::assemble::list_at;
use crate::bundle_list::{Placed, Resource};
use crate::ebx_write::Draft;
use crate::mesh::{bones_used, Mesh};
use crate::model::Model;
use crate::scenery::{resource_id, texture_files, File};
use crate::skeleton::{self, Skeleton};
use crate::stack::Writer;
use crate::texture::Texture;
use crate::{bytes, kinds, mesh_write, Error, Result};

const SKELETON: &str = "characters/_soldier/_soldierskeleton";
/// The soldier whose files show how all of them are laid out.
const CHARACTER: &str = "mica/characters/grafton/ger/assault/cd_gra_ger_assault";
const LAID_OUT_IN: &str = "characters.toc";
const SEEN_BUNDLE: &str = "cd_gra_ger_assaultpf_gra_ger_assault_body_01_bundle_3p";
const HEAD_BUNDLE: &str = "cd_gra_ger_assaultpf_gra_ger_assault_head_01_bundle_3p";
const OWN_BUNDLE: &str = "cd_gra_ger_assaultpf_gra_ger_assault_body_01_bundle_1p";
const BODY_MESH: &str = "mica/characters/grafton/ger/shared/body/body_01/gra_ger_body_01_mesh";
const OWN_MESH: &str = "mica/characters/grafton/ger/shared/body/body_01/gra_ger_body_01_1p_mesh";
const ARMS_MESH: &str = "mica/characters/grafton/ger/shared/body/body_01/gra_ger_body_01_1parms_mesh";
const UNLOCKS: [&str; 2] = [
    "mica/characters/grafton/ger/assault/body/body_01/pf_gra_ger_assault_body_01_unlock",
    "mica/characters/grafton/ger/assault/head/head_01/pf_gra_ger_assault_head_01_unlock",
];
/// Files below this are that soldier's own, and never ours.
const NOT_OURS: &str = "/grafton/";
/// A list with one character, and who speaks for each side.
const LIST: &str = "heroes/alpha/characterlist_alpha";
const SPEAKERS: [&str; 2] = ["characters/ai/cd/cd_ai_us_m_assault", "characters/ai/cd/cd_ai_rus_m_assault"];

const TEXTURE_GROUP: &str = "Default";
/// Of the surface, from 0 to 255.
const SMOOTHNESS: u8 = 70;
/// All that is seen has the material of this part.
const TORSO: &str = "M_Torso";
const FAR: &str = "M_LOD4";

const NAME_HASH_AT: usize = 0x68;
const LOD_HASH_AT: usize = 0x94;
const LOD_CHUNK_AT: usize = 0x68;
/// In the file beside a mesh.
const MESH_RESOURCE_AT: usize = 64;
const MESH_HASH_AT: usize = 140;
/// In a list of materials.
const ENTRIES_AT: usize = 32;
const ENTRY_MESH_AT: usize = 8;
/// In what a bundle places.
const PLACED: &str = "MeshRuntimeDataContainer";
const PLACING: &str = "DataContainerCollectionBlueprint";
const PLACES_AT: usize = 104;
const PLACED_MESH_AT: usize = 40;
const PLACED_ID_AT: usize = 128;
const PLACED_SLOT_AT: usize = 144;
const PLACED_PLACE_AT: usize = 168;
const GUID_SIZE: usize = 16;
/// In a character.
const UNLOCKS_AT: usize = 80;
const NUMBER_AT: usize = 128;
const DEFINED: &str = "DefinitionMesh";
const OWN_BUNDLE_AT: usize = 64;
const SEEN_BUNDLE_AT: usize = 192;
const VOICE: &str = "VoiceOverMetaData";
const SPEAKERS_AT: usize = 24;
const SPEAKER_NUMBER_AT: usize = 48;
/// In an unlock.
const OWNED: &str = "OwnedUnlockAsset";
const NAME_AT: usize = 24;
const SHORT_NAME_AT: usize = 40;
const UNLOCK_NUMBER_AT: usize = 48;
/// In a list of characters, and in a kit.
const CHARACTERS_AT: usize = 32;
const KIT_LIST_AT: usize = 80;
const KIT_ROW_AT: usize = 112;

/// What a team can be told to wear, and the names of that.
const OUTFITS: &str = "heroes/_shared/soldiervisualcustomizationoverrides";
const OUTFIT_NAMES: &str = "heroes/_shared/soldiervisualcustomizationoverridecategories";
const SIDES: [&str; 2] = ["GreenTeam", "RedTeam"];
const OUTFIT_ROWS_AT: usize = 32;
const OUTFIT_ROW_SIZE: usize = 16;
/// In a specialist's unlocks: a look for the whole soldier.
const WHOLE: &str = "_set_";
const PRESETS_AT: usize = 32;
const PRESET_TAGS_AT: usize = 24;
const PRESET_UNLOCK_AT: usize = 32;
const TAGS_AT: usize = 24;
const HAIR_BUNDLE_AT: usize = 128;
/// What a look sets in its shaders, such as the skin's colour.
const STATES_AT: usize = 240;
const LOOK_UNLOCKS_AT: usize = 272;
/// How many meshes a look has, and its lists with a row for each.
const ROOM_AT: usize = 332;
const PER_MESH: [usize; 2] = [232, MARKS_AT];
const MARKS_AT: usize = 248;
const MARKS_ROW_SIZE: usize = 16;
/// Ours: what players see of themselves, twice, and the body.
const MESHES: u32 = 3;
const HEAD_MESHES: u32 = 1;

type Id = (Guid, Guid);

/// A chunk of the game's: whose it is, its id and data, and
/// from where on a bundle has it.
struct Shared {
    owner: String,
    guid: Guid,
    data: Vec<u8>,
    start: u32,
}

struct Bundle {
    name: String,
    files: Vec<File>,
    shared: Vec<Shared>,
}

pub struct Soldier {
    /// For the level's bundle.
    files: Vec<File>,
    bundles: Vec<Bundle>,
    /// What all others see, and what players see of themselves.
    seen_bundle: String,
    own_bundle: String,
    /// The list that kits name, with this soldier alone.
    pub list: Id,
    /// What the level's lists of networked objects, and of
    /// unlocks, have to know.
    pub networked: Vec<Id>,
    pub unlocks: Vec<Id>,
}

impl Soldier {
    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.files.iter().chain(self.bundles.iter().flat_map(|bundle| &bundle.files))
    }

    pub fn save(&self, output: &Writer) -> Result<()> {
        self.files.iter().try_for_each(|file| file.save(output, &format!("{FOLDER}/{LIKE}")))?;
        for bundle in &self.bundles {
            output.new_bundle(&bundle.name)?;
            bundle.files.iter().try_for_each(|file| file.save(output, &bundle.name))?;
            for chunk in &bundle.shared {
                if chunk.start == 0 {
                    output.new_chunk(&bundle.name, &chunk.owner, &chunk.guid, &chunk.data)?;
                } else {
                    output.streamed_chunk(&bundle.name, &chunk.owner, &chunk.guid, &chunk.data, chunk.start)?;
                }
            }
        }
        Ok(())
    }
}

/// The models of a soldier, posed like the game's at rest.
struct Shape {
    /// The nearest level of detail first.
    bodies: Vec<Model>,
    arms: Model,
}

impl Shape {
    fn load(plan: &plan::Soldier, folder: &Path, skeleton: &Skeleton) -> Result<Shape> {
        let load = |name: &String| {
            let mut model = Model::load(&inside(folder, name)?).map_err(|e| Error::new(format!("{name}: {e}")))?;
            skeleton::fit(&mut model, skeleton).map_err(|e| Error::new(format!("{name}: {e}")))?;
            Ok(model)
        };
        let mut bodies = plan.bodies.iter().map(load).collect::<Result<Vec<_>>>()?;
        if let Some(carried) = &plan.carries {
            let mut thing = Model::load(&inside(folder, &carried.model)?)?;
            let bone = skeleton.number(&carried.bone).ok_or_else(|| Error::new(format!("a soldier has no bone {}", carried.bone)))?;
            thing.attach(bone);
            bodies.iter_mut().for_each(|body| body.join(&thing));
        }
        bodies.iter_mut().for_each(Model::tidy);
        let mut arms = load(&plan.arms)?;
        arms.tidy();
        Ok(Shape { bodies, arms })
    }
}

/// The ids of a soldier's three pictures.
struct Skin {
    colour: Id,
    normal: Id,
    /// Where it has camouflage and finer detail: nowhere.
    detail: Id,
}

impl Skin {
    fn make(files: &mut Vec<File>, path: &str, picture: &Path) -> Result<Skin> {
        let mut colour = image::open(picture).map_err(|e| Error::new(format!("{}: {e}", picture.display())))?.into_rgba8();
        colour.pixels_mut().for_each(|pixel| pixel.0[3] = SMOOTHNESS);
        let plain = |colour| RgbaImage::from_pixel(4, 4, Rgba(colour));
        let mut add = |end: &str, image: &RgbaImage, is_colour| texture_files(files, &format!("{path}_{end}"), TEXTURE_GROUP, |chunk| Texture::new(image, is_colour, chunk));
        Ok(Skin {
            colour: add("cs", &colour, true)?,
            normal: add("nx", &plain([128, 128, 128, 0]), false)?,
            detail: add("id", &plain([0, 0, 0, 255]), false)?,
        })
    }

    /// Ours in the place of a picture of the other soldier's.
    fn instead_of(&self, path: &str) -> Option<Id> {
        let own = [("_cs", self.colour), ("_nx", self.normal), ("_id", self.detail)];
        own.into_iter().find(|(end, _)| path.contains(NOT_OURS) && path.ends_with(end)).map(|(_, id)| id)
    }
}

/// What the files of the other soldier become.
struct Change<'a> {
    files: &'a Files<'a>,
    skin: &'a Skin,
    moved: HashMap<Id, Id>,
}

impl Change<'_> {
    /// Let a file name ours. What is left of the other soldier
    /// is not named any more.
    fn apply(&self, file: &mut Draft) -> Result<()> {
        for at in file.references() {
            let Some(old) = file.imported(at) else { continue };
            let picture = || self.files.path(&old.0).and_then(|path| self.skin.instead_of(path));
            if let Some(new) = self.moved.get(&old).copied().or_else(picture) {
                file.import(at, new.0, new.1)?;
            }
        }
        file.forget_files(&|id| !self.files.path(id).is_some_and(|path| path.contains(NOT_OURS)))
    }
}

/// A path as long as another, so that it fits in its place.
fn as_long(path: &str, end: &str, like: &str) -> Result<String> {
    let free = like.len().checked_sub(path.len() + end.len());
    let free = free.ok_or_else(|| Error::new(format!("{path} is too long a name for a soldier")))?;
    Ok(format!("{path}{}{end}", "_".repeat(free)))
}

fn read(files: &Files, path: &str, kind: &str) -> Result<Vec<u8>> {
    let file = files.store.find(path, kind).ok_or_else(|| Error::new(format!("the game has no {kind} {path}")))?;
    files.store.read(&files.store.index.entries[file])
}

/// Which model each section of a mesh shows, by the level.
type Filling<'a> = dyn Fn(usize, &str) -> Option<&'a Model> + Sync + 'a;

/// A mesh laid out like one of the game's, of our geometry.
/// Adds it to `change`, which has to have the pictures.
fn mesh(change: &mut Change, skeleton: &Skeleton, like: &str, path: &str, fill: &Filling, out: &mut Vec<File>) -> Result<()> {
    let files = change.files;
    let mut raw = read(files, like, kinds::MESH)?;
    let old: Vec<Guid> = Mesh::parse(&raw)?.lods.iter().map(|lod| lod.chunk).collect();
    bytes::replace(&mut raw, like.as_bytes(), path.as_bytes());
    raw[NAME_HASH_AT..NAME_HASH_AT + 4].copy_from_slice(&bytes::name_hash(path).to_le_bytes());
    let places: Vec<usize> = Mesh::parse(&raw)?.lods.iter().map(|lod| lod.at).collect();
    for (level, at) in places.into_iter().enumerate() {
        raw[at + LOD_CHUNK_AT..][..GUID_SIZE].copy_from_slice(&id_of(&format!("{path}/level {level}")));
        raw[at + LOD_HASH_AT..][..4].copy_from_slice(&bytes::name_hash(&format!("{path}_lod{level}")).to_le_bytes());
    }
    let parsed = Mesh::parse(&raw)?;
    let mut chunks = Vec::new();
    for ((level, lod), old) in parsed.lods.iter().enumerate().zip(old) {
        let data = files.store.chunk(&old)?.ok_or_else(|| Error::new(format!("{like} is not installed")))?;
        let used = bones_used(&lod.shapes_in(&data)?);
        let mut models: Vec<Option<Model>> = lod.sections.iter().map(|section| fill(level, &section.name).cloned()).collect();
        for model in models.iter_mut().flatten() {
            skeleton::restrict(model, skeleton, &used)?;
        }
        let models: Vec<Option<&Model>> = models.iter().map(Option::as_ref).collect();
        let data = mesh_write::rebuild(&mut raw, lod, &models).map_err(|e| Error::new(format!("{path} level {level}: {e}")))?;
        chunks.push((lod.chunk, data));
    }

    let resource = stock_resource(files, like)?;
    let (mut asset, moved) = copy_of(files, like, path)?;
    let at = asset.at(0)?;
    if !asset.resource_at(at + MESH_RESOURCE_AT) {
        return Err(Error::new(format!("{like} does not name its mesh where it should")));
    }
    let resource = Resource { id: resource_id(path), ..resource };
    asset.put(at + MESH_RESOURCE_AT, &resource.id.to_le_bytes())?;
    asset.put(at + MESH_HASH_AT, &bytes::name_hash(path).to_le_bytes())?;
    change.apply(&mut asset)?;
    change.moved.extend(moved);
    out.push(File::Ebx(path.to_owned(), asset.to_bytes()));
    out.push(File::Mesh(path.to_owned(), resource, raw, chunks));
    Ok(())
}

fn table(files: &Files) -> Result<Toc> {
    let path = files.store.archive.tables().into_iter().find(|path| path.ends_with(LAID_OUT_IN));
    Toc::open(&path.ok_or_else(|| Error::new("the game has no table of characters"))?)
}

/// What the bundle's list says about a mesh.
fn stock_resource(files: &Files, path: &str) -> Result<Resource> {
    let table = table(files)?;
    let kind = kinds::resource(kinds::MESH).flatten().ok_or_else(|| Error::new("meshes have no type"))?;
    for row in table.bundles.iter().filter(|row| [SEEN_BUNDLE, OWN_BUNDLE].iter().any(|name| row.name.ends_with(name))) {
        let (list, _, places) = table.bundle_parts(&files.store.archive, row)?;
        if let Some(found) = Placed::parse(&list, places)?.list.resource(path, kind) {
            return Ok(found);
        }
    }
    Err(Error::new(format!("no soldier has the mesh {path}")))
}

/// One of a soldier's bundles, like one of the game's. It shows
/// the meshes in `change`, in the slot that `slot` is for.
fn bundle(change: &Change, like: &str, name: &str, slot: &Slot,has: &HashSet<String>) -> Result<Bundle> {
    let files = change.files;
    let table = table(files)?;
    let row = table.bundles.iter().find(|row| row.name.ends_with(like)).ok_or_else(|| Error::new(format!("the game has no bundle {like}")))?;
    let (list, _, places) = table.bundle_parts(&files.store.archive, row)?;
    let list = Placed::parse(&list, places)?.list;
    let contents = table.bundle(&files.store.archive, row)?;
    let starts: HashMap<Guid, u32> = contents.chunks.iter().map(|chunk| (chunk.guid, chunk.start)).collect();
    let mut out = Bundle { name: name.to_owned(), files: Vec::new(), shared: Vec::new() };
    for item in &contents.items {
        let own_name = item.name.strip_prefix(like).map(|end| format!("{name}{end}"));
        let Some(path) = own_name else {
            // the shaders, and what they and all soldiers share
            let kind = item.resource.map(|kind| kinds::name(Some(kind)));
            let is_soldiers = item.name.contains(NOT_OURS) || kind.as_deref().is_some_and(|kind| kind.starts_with("cloth"));
            if is_soldiers || has.contains(&item.name) {
                continue;
            }
            let data = files.store.archive.read(item.place)?;
            let Some(number) = item.resource else {
                out.files.push(File::Ebx(item.name.clone(), data));
                continue;
            };
            let about = list.resource(&item.name, number).ok_or_else(|| Error::new(format!("{} is not listed", item.name)))?;
            if kind.as_deref() == Some(kinds::TEXTURE) {
                let guid = Texture::parse(&data)?.chunk;
                let pixels = files.store.chunk(&guid)?.ok_or_else(|| Error::new(format!("{} has no pixels", item.name)))?;
                out.shared.push(Shared { owner: item.name.clone(), guid, data: pixels, start: starts.get(&guid).copied().unwrap_or(0) });
            }
            out.files.push(File::Resource(item.name.clone(), about, data));
            continue;
        };
        if let Some(number) = item.resource {
            let about = list.resource(&item.name, number).ok_or_else(|| Error::new(format!("{} is not listed", item.name)))?;
            let data = files.store.archive.read(item.place)?;
            let id = resource_id(&format!("{path} {number}"));
            out.files.push(File::Resource(path, Resource { id, ..about }, data));
            continue;
        }
        let (mut file, _) = copy_of(files, &item.name, &path)?;
        let is_ours = |file: &Draft, at: usize| file.imported(at).is_some_and(|mesh| change.moved.contains_key(&mesh));
        if item.name == like {
            show(&mut file, &path, slot, &is_ours)?;
        } else if is_a(&file, 0, "MeshVariationDatabase") {
            let entries = file.at(0)? + ENTRIES_AT;
            keep_rows(&mut file, entries, &|file, _, row| is_ours(file, row + ENTRY_MESH_AT))?;
        }
        change.apply(&mut file)?;
        out.files.push(File::Ebx(path, file.to_bytes()));
    }
    Ok(out)
}

/// Let a bundle only place our meshes.
fn show(file: &mut Draft, path: &str, slot: &Slot,is_ours: &dyn Fn(&Draft, usize) -> bool) -> Result<()> {
    let placing = (0..file.len()).find(|&object| is_a(file, object, PLACING)).ok_or_else(|| Error::new("a soldier's bundle places nothing"))?;
    let list = file.at(placing)? + PLACES_AT;
    keep_rows(file, list, &|file, _, row| file.target(row).is_some_and(|at| is_ours(file, at + PLACED_MESH_AT)))?;
    if file.list(list)?.1 == 0 {
        return Err(Error::new("a soldier's bundle shows nothing of ours"));
    }
    for object in (0..file.len()).filter(|&object| is_a(file, object, PLACED)).collect::<Vec<_>>() {
        let at = file.at(object)?;
        file.put(at + PLACED_ID_AT, &id_of(&format!("{path}/placed {object}")))?;
        file.put(at + PLACED_SLOT_AT, &slot.id)?;
        if let Some(place) = slot.only_place {
            file.put(at + PLACED_PLACE_AT, &place.to_le_bytes())?;
        }
    }
    Ok(())
}

/// Where the meshes of a bundle go on a character.
struct Slot {
    id: Vec<u8>,
    /// A look has a list of its meshes, each at a place. The game
    /// writes behind the list when a place is too high. None to
    /// keep those of the bundle that ours is like.
    only_place: Option<u32>,
}

/// The slot that a bundle's meshes are in.
fn slot_of(files: &Files, bundle: &str, only_place: Option<u32>) -> Result<Slot> {
    let file = files.open(bundle)?;
    let placed = (0..file.len()).find(|&object| is_a(&file, object, PLACED)).ok_or_else(|| Error::new("a soldier's bundle places nothing"))?;
    Ok(Slot { id: file.read(file.at(placed)? + PLACED_SLOT_AT, GUID_SIZE)?.to_vec(), only_place })
}

/// Give a look room for as many meshes as it has. All looks of
/// the game have just that.
fn fit_room(file: &mut Draft, look: usize, meshes: u32) -> Result<()> {
    let at = file.at(look)?;
    let room = bytes::u32_le(file.read(at + ROOM_AT, 4)?, 0)?;
    for field in PER_MESH {
        let (_, count) = file.list(at + field)?;
        if count != room as usize || meshes > room {
            return Err(Error::new(format!("a look has {count} rows for {room} meshes, and ours has {meshes}")));
        }
        keep_rows(file, at + field, &|_, number, _| number < meshes as usize)?;
    }
    file.put(at + ROOM_AT, &meshes.to_le_bytes())?;
    show_always(file, look)
}

/// The game hides meshes by their marks, such as a backpack or
/// a wingsuit. Ours have none, and are always seen.
fn show_always(file: &mut Draft, look: usize) -> Result<()> {
    // all empty lists of a file are one
    let empty = find(file, DEFINED).into_iter().find_map(|object| {
        let (start, count) = file.list(file.at(object).ok()? + MARKS_AT).ok()?;
        let mut rows = (0..count).map(|row| start + MARKS_ROW_SIZE * row);
        rows.find(|&row| file.list(row).is_ok_and(|(_, marks)| marks == 0)).and_then(|row| file.target(row))
    });
    let empty = empty.ok_or_else(|| Error::new("a character marks all of its meshes"))?;
    let (start, count) = file.list(file.at(look)? + MARKS_AT)?;
    (0..count).try_for_each(|row| file.point(start + MARKS_ROW_SIZE * row, empty))
}

/// Keep some rows of a list, by their numbers and places. How
/// large a row is comes from the file, which says so.
fn keep_rows(file: &mut Draft, field: usize, keep: &dyn Fn(&Draft, usize, usize) -> bool) -> Result<()> {
    let (start, count) = file.list(field)?;
    if count == 0 {
        return Ok(());
    }
    let (_, size) = list_at(file, start)?.ok_or_else(|| Error::new("a soldier's list does not say what is in it"))?;
    file.keep_rows(field, size, &|file, row| keep(file, (row - start) / size, row))
}

fn number_of(name: &str) -> [u8; 4] {
    let id = id_of(&format!("{name}/number"));
    [id[0], id[1], id[2], id[3]]
}

fn find(file: &Draft, kind: &str) -> Vec<usize> {
    (0..file.len()).filter(|&object| is_a(file, object, kind)).collect()
}

/// Who a character of the game's sounds like.
fn speaker(files: &Files, path: &str) -> Result<(Id, Vec<u8>)> {
    let file = files.open(path)?;
    let silent = || Error::new(format!("{path} has no voice"));
    let voice = file.at(*find(&file, VOICE).first().ok_or_else(silent)?)?;
    let (row, _) = file.list(voice + SPEAKERS_AT)?;
    Ok((file.imported(row).ok_or_else(silent)?, file.read(voice + SPEAKER_NUMBER_AT, 4)?.to_vec()))
}

/// The character file. Returns its ids, and those of the unlock
/// that is in it.
fn character(files: &Files, path: &str, bundles: [&str; 3], unlocks: &[Replaced; 2], side: usize) -> Result<(Draft, Id, Id)> {
    let [seen, head, own] = bundles;
    let (mut file, moved) = copy_of(files, CHARACTER, path)?;
    let (voice, number) = speaker(files, SPEAKERS[side])?;
    for object in find(&file, VOICE) {
        let at = file.at(object)?;
        let has_voice = file.target(at + SPEAKERS_AT).is_some_and(|to| file.list_description(to).is_some_and(|(count, _)| count > 0));
        if has_voice {
            let (row, _) = file.list(at + SPEAKERS_AT)?;
            file.import(row, voice.0, voice.1)?;
            file.put(at + SPEAKER_NUMBER_AT, &number)?;
        }
    }
    let mut renamed = 0;
    for object in find(&file, DEFINED) {
        for field in [OWN_BUNDLE_AT, SEEN_BUNDLE_AT] {
            let Some(text) = file.target(file.at(object)? + field) else { continue };
            let old = file.text(text)?.to_lowercase();
            let new = [(SEEN_BUNDLE, seen), (HEAD_BUNDLE, head), (OWN_BUNDLE, own)].into_iter().find(|(stock, _)| old == *stock);
            if let Some((stock, new)) = new {
                file.put_row(file.at(object)? + field, &text_row(new))?;
                renamed += 1;
                if stock != OWN_BUNDLE {
                    fit_room(&mut file, object, if stock == HEAD_BUNDLE { HEAD_MESHES } else { MESHES })?;
                }
            }
        }
    }
    if renamed != bundles.len() {
        return Err(Error::new(format!("a character names {renamed} bundles, not {}", bundles.len())));
    }
    let (start, count) = file.list(file.at(0)? + UNLOCKS_AT)?;
    for at in (0..count).map(|row| start + GUID_SIZE * row) {
        let known = unlocks.iter().find(|(old, _)| file.read(at, GUID_SIZE).is_ok_and(|id| id == old.1));
        let (_, new) = known.ok_or_else(|| Error::new("a character has an unknown unlock"))?;
        file.put(at, &new.1)?;
    }
    for at in file.references() {
        let known = unlocks.iter().find(|(old, _)| file.imported(at) == Some(*old));
        if let Some((_, new)) = known {
            file.import(at, new.0, new.1)?;
        }
    }
    file.put(file.at(0)? + NUMBER_AT, &number_of(path))?;
    let owned = *find(&file, OWNED).first().ok_or_else(|| Error::new("a character has no unlock"))?;
    for field in [NAME_AT, SHORT_NAME_AT] {
        file.put_row(file.at(owned)? + field, &text_row(path))?;
    }
    file.put(file.at(owned)? + UNLOCK_NUMBER_AT, &number_of(&format!("{path}/unlock")))?;
    let owned = (file.guid(), file.object_guid(owned).ok_or_else(|| Error::new("an unlock has no id"))?);
    Ok((file, main_of(&moved)?.1, owned))
}

/// `name` is the soldier's in small letters, `own` the folder of
/// its files, and `has` what a match has loaded anyway.
pub fn make(files: &Files, plan: &plan::Soldier, folder: &Path, own: &str, name: &str, side: usize, has: &HashSet<String>) -> Result<Soldier> {
    let skeleton = Skeleton::parse(&read(files, SKELETON, kinds::EBX)?)?;
    let shape = Shape::load(plan, folder, &skeleton)?;
    let mut out = Vec::new();
    let path = format!("{own}/{name}");
    let skin = Skin::make(&mut out, &format!("{path}_skin"), &inside(folder, &plan.picture)?)?;

    let change = || Change { files, skin: &skin, moved: HashMap::new() };
    let (mut seen, mut head, mut arms) = (change(), change(), change());
    let last = shape.bodies.len() - 1;
    let body = |level: usize, section: &str| [TORSO, FAR].contains(&section).then(|| &shape.bodies[level.min(last)]);
    // each is in the bundle that has what it needs
    let (mut of_body, mut of_head, mut of_arms) = (Vec::new(), Vec::new(), Vec::new());
    mesh(&mut seen, &skeleton, BODY_MESH, &as_long(&format!("{path}_body"), "_mesh", BODY_MESH)?, &body, &mut of_body)?;
    // the head is on the body, and its own slot shows nothing
    mesh(&mut head, &skeleton, BODY_MESH, &as_long(&format!("{path}_head"), "_mesh", BODY_MESH)?, &|_, _| None, &mut of_head)?;
    let hands = |_: usize, section: &str| (section == TORSO).then_some(&shape.arms);
    mesh(&mut arms, &skeleton, ARMS_MESH, &as_long(&format!("{path}_arms"), "_mesh", ARMS_MESH)?, &hands, &mut of_arms)?;
    mesh(&mut arms, &skeleton, OWN_MESH, &as_long(&format!("{path}_own"), "_mesh", OWN_MESH)?, &|_, _| None, &mut of_arms)?;

    let in_map = format!("{FOLDER}/soldiers/{name}");
    let names = ["body", "head", "own"].map(|part| format!("{in_map}_{part}"));
    let slots = [slot_of(files, SEEN_BUNDLE, None)?, slot_of(files, HEAD_BUNDLE, Some(0))?, slot_of(files, OWN_BUNDLE, None)?];
    let jobs = [(&seen, SEEN_BUNDLE, &slots[0], &names[0]), (&head, SEEN_BUNDLE, &slots[1], &names[1]), (&arms, OWN_BUNDLE, &slots[2], &names[2])];
    let mut bundles = jobs.into_par_iter().map(|(change, like, slot, name)| bundle(change, like, name, slot, has)).collect::<Result<Vec<_>>>()?;
    bundles.iter_mut().zip([of_body, of_head, of_arms]).for_each(|(bundle, meshes)| bundle.files.extend(meshes));

    let mut unlocks = Vec::new();
    for (stock, part) in UNLOCKS.iter().zip(["body", "head"]) {
        let path = format!("{path}_{part}_unlock");
        let (mut file, moved) = copy_of(files, stock, &path)?;
        file.put_row(file.at(0)? + SHORT_NAME_AT, &text_row(&format!("{name}_{part}")))?;
        file.put(file.at(0)? + UNLOCK_NUMBER_AT, &number_of(&path))?;
        out.push(File::Ebx(path, file.to_bytes()));
        unlocks.push(main_of(&moved)?);
    }
    let unlocks: [Replaced; 2] = unlocks.try_into().map_err(|_| Error::new("a soldier has two unlocks"))?;
    // it names bundles by the map's name, so it goes by it too
    let (file, character, owned) = character(files, &in_map, [&names[0], &names[1], &names[2]], &unlocks, side)?;
    out.push(File::Ebx(in_map, file.to_bytes()));

    let list_path = format!("{path}_list");
    let (mut file, moved) = copy_of(files, LIST, &list_path)?;
    let (row, count) = file.list(file.at(0)? + CHARACTERS_AT)?;
    if count != 1 {
        return Err(Error::new("a list of characters has another length than expected"));
    }
    file.import(row, character.0, character.1)?;
    file.forget_files(&|_| true)?;
    out.push(File::Ebx(list_path, file.to_bytes()));
    let own_unlocks = vec![owned, unlocks[0].1, unlocks[1].1];
    let networked = [vec![character], own_unlocks.clone()].concat();
    let [seen_bundle, _, own_bundle] = names;
    Ok(Soldier { files: out, bundles, seen_bundle, own_bundle, list: main_of(&moved)?.1, networked, unlocks: own_unlocks })
}

/// A set of looks that a specialist can wear.
struct Preset {
    object: usize,
    /// The object that says what it is for, if any.
    tags: Option<usize>,
    unlock: Option<Id>,
}

fn object_at(file: &Draft, at: Option<usize>) -> Option<usize> {
    (0..file.len()).find(|&object| file.at(object).ok() == at)
}

fn presets(file: &Draft) -> Result<Vec<Preset>> {
    let (start, count) = file.list(file.at(0)? + PRESETS_AT)?;
    (0..count).map(|row| {
        let at = file.target(start + POINTER_SIZE * row).ok_or_else(|| Error::new("a specialist has an empty preset"))?;
        let object = object_at(file, Some(at)).ok_or_else(|| Error::new("a specialist's preset is no object"))?;
        let tags = file.target(at + PRESET_TAGS_AT).and_then(|to| object_at(file, Some(to)));
        Ok(Preset { object, tags, unlock: file.imported(at + PRESET_UNLOCK_AT) })
    }).collect()
}

/// What marks the looks of each side, as the game's events use
/// it: the first is the green team, the other the red one.
fn marks(files: &Files) -> Result<[Id; 2]> {
    let (rows, names) = (files.open(OUTFITS)?, files.open(OUTFIT_NAMES)?);
    let (start, count) = rows.list(rows.at(0)? + OUTFIT_ROWS_AT)?;
    let mark = |wanted: &str| {
        let row = (0..count).map(|row| start + OUTFIT_ROW_SIZE * row).find(|&at| {
            let name = rows.imported(at).and_then(|(_, object)| names.number_of(&object)).and_then(|object| names.target(names.at(object).ok()? + NAME_AT));
            name.is_some_and(|at| names.text(at).is_ok_and(|name| name == wanted))
        });
        let row = row.ok_or_else(|| Error::new(format!("the game has no outfits for {wanted}")))?;
        rows.imported(rows.list(row + POINTER_SIZE)?.0).ok_or_else(|| Error::new("a side's outfits have no mark"))
    };
    Ok([mark(SIDES[0])?, mark(SIDES[1])?])
}

/// The game's specialists as this map has them: a match that
/// tells a team to wear green or red gets ours. Their kits and
/// all else stay as they are. Returns paths and files.
///
/// `kits` is the team's file, and `map` the map's final name.
/// `is_swapped` when the second soldier is that of team 1.
pub fn outfits(files: &Files, kits: &Draft, kits_at: usize, soldiers: &[Soldier; 2], is_swapped: bool, map: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut marks = marks(files)?;
    if is_swapped {
        marks.reverse();
    }
    let (start, count) = kits.list(kits.at(0)? + kits_at)?;
    let specialists = (0..count).map(|row| {
        let follow = |file: &Draft, at: usize| -> Result<String> {
            let next = file.imported(at).and_then(|(file, _)| files.path(&file));
            Ok(next.ok_or_else(|| Error::new("a kit has no specialist"))?.to_owned())
        };
        let kit = files.open(&follow(kits, start + POINTER_SIZE * row)?)?;
        let list = files.open(&follow(&kit, kit.at(0)? + KIT_LIST_AT)?)?;
        follow(&list, list.list(list.at(0)? + CHARACTERS_AT)?.0)
    }).collect::<Result<Vec<_>>>()?;
    specialists.into_par_iter().map(|path| {
        let mut file = files.open(&path)?;
        for (soldier, mark) in soldiers.iter().zip(&marks) {
            wear(files, &mut file, soldier, mark, map).map_err(|e| Error::new(format!("{path}: {e}")))?;
        }
        Ok((path, file.to_bytes()))
    }).collect()
}

/// Turn one of a specialist's whole outfits into a soldier of
/// ours, and let it be the one that has this mark.
fn wear(files: &Files, file: &mut Draft, soldier: &Soldier, mark: &Id, map: &str) -> Result<()> {
    let all = presets(file)?;
    let has_mark = |tags: usize| -> Result<bool> {
        let (start, count) = file.list(file.at(tags)? + TAGS_AT)?;
        Ok((0..count).any(|row| file.imported(start + POINTER_SIZE * row) == Some(*mark)))
    };
    let marked = all.iter().find(|preset| preset.tags.is_some_and(|tags| has_mark(tags).unwrap_or(false)));
    let marked = marked.ok_or_else(|| Error::new("no outfit has a side's mark"))?;
    let tags = marked.tags.ok_or_else(|| Error::new("no outfit has a side's mark"))?;
    // one that covers all of the soldier, and that no event uses
    let is_whole = |preset: &&Preset| preset.tags.is_none() && preset.unlock.and_then(|(unlock, _)| files.path(&unlock)).is_some_and(|path| path.contains(WHOLE));
    let ours = all.iter().rev().find(is_whole).ok_or_else(|| Error::new("there is no whole outfit left"))?;
    let worn = find(file, DEFINED).into_iter().find(|&object| {
        let unlocks = file.at(object).and_then(|at| file.list(at + LOOK_UNLOCKS_AT));
        unlocks.is_ok_and(|(start, count)| count > 0 && file.imported(start) == ours.unlock)
    });
    let worn = worn.ok_or_else(|| Error::new("an outfit has no meshes"))?;

    file.unlink(file.at(marked.object)? + PRESET_TAGS_AT)?;
    file.point(file.at(ours.object)? + PRESET_TAGS_AT, file.at(tags)?)?;
    for (field, bundle) in [(OWN_BUNDLE_AT, &soldier.own_bundle), (SEEN_BUNDLE_AT, &soldier.seen_bundle)] {
        // a specialist's file does not go by the map's name, so
        // the installer leaves it as it is
        file.put_row(file.at(worn)? + field, &text_row(&bundle.replace(LIKE, map)))?;
    }
    file.unlink(file.at(worn)? + HAIR_BUNDLE_AT)?;
    let states = file.at(worn)? + STATES_AT;
    if file.target(states).is_some() {
        keep_rows(file, states, &|_, _, _| false)?;
    }
    fit_room(file, worn, MESHES)
}

/// A kit of the game's for a soldier of ours. It keeps its gear
/// and abilities, and only looks different. This is for bots:
/// menus do not know the kits of players by any other id.
pub fn kit(files: &Files, stock: &Guid, path: &str, soldier: &Soldier) -> Result<(File, Id)> {
    let stock = files.path(stock).ok_or_else(|| Error::new("a team has an unknown kit"))?;
    let (mut file, moved) = copy_of(files, stock, path)?;
    let at = file.at(0)?;
    file.import(at + KIT_LIST_AT, soldier.list.0, soldier.list.1)?;
    file.put(at + KIT_ROW_AT, &0u32.to_le_bytes())?;
    file.forget_files(&|_| true)?;
    Ok((File::Ebx(path.to_owned(), file.to_bytes()), main_of(&moved)?.1))
}
