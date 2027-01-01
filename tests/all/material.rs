//! Checks that new meshes' and textures' files are like the game's own.
use crate::store;
use bf2042_explorer::{archive::{Guid, Toc}, assemble::says, bytes, ebx_write::Draft, kinds, material::{self, Material, MeshAsset, Shading, Value}, texture::Texture};
use image::{Rgba, RgbaImage};
use rayon::prelude::*;

fn text(file: &Draft, at: usize) -> Option<String> {
    let start = file.target(at)?;
    let mut out = Vec::new();
    while let Ok([letter]) = file.read(start + out.len(), 1) {
        if *letter == 0 { break }
        out.push(*letter);
    }
    String::from_utf8(out).ok()
}

fn wide(file: &Draft, at: usize) -> u64 {
    bytes::u64_le(file.read(at, 8).unwrap(), 0).unwrap()
}

/// The named files in a list, such as textures.
fn named(file: &Draft, field: usize) -> Option<Vec<(String, (Guid, Guid))>> {
    let (rows, count) = file.list(field).ok()?;
    (0..count).map(|k| Some((text(file, rows + 16 * k)?, file.imported(rows + 16 * k + 8)?))).collect()
}

fn values(file: &Draft, field: usize) -> Option<Vec<Value>> {
    let (rows, count) = file.list(field).ok()?;
    let row = |at: usize| {
        let raw = file.read(at, 32).ok()?;
        let value = std::array::from_fn(|i| bytes::f32_le(raw, 4 * i).unwrap());
        Some(Value { name: text(file, at + 16)?, value, kind: bytes::u32_le(raw, 24).ok()? })
    };
    (0..count).map(|k| row(rows + 32 * k)).collect()
}

/// Read what makes this mesh its own, if it has nothing that we cannot write.
fn mesh(raw: &[u8]) -> Option<MeshAsset> {
    let file = Draft::parse(raw).ok()?;
    let at = file.at(0).ok()?;
    let (listed, count) = file.list(at + 32).ok()?;
    let materials = (0..count)
        .map(|row| {
            let at = file.target(listed + 8 * row)?;
            let i = (1..file.len()).find(|&i| file.at(i).ok() == Some(at))?;
            let is_plain = [64, 72].iter().all(|&o| file.list(at + o).is_ok_and(|l| l.1 == 0));
            let shading = Shading { shader: file.imported(at + 32)?, choices: named(&file, at + 24)?, textures: named(&file, at + 40)?, values: values(&file, at + 48)? };
            (is_plain && file.kind(i)?.name == "MeshMaterial").then_some(Material { guid: file.object_guid(i)?, way: 0, shading })
        })
        .collect::<Option<Vec<_>>>()?;
    let is_plain = wide(&file, at + 72) == 0 && wide(&file, at + 80) == 0 && wide(&file, at + 104) == 0 && wide(&file, at + 112) == u64::MAX
        && wide(&file, at + 120) == 0x3f80_0000_3e4c_cccd && wide(&file, at + 144) == 0x42aa_0000_0000_0000 && wide(&file, at + 152) == 0x0100_0000_0001_0100;
    is_plain.then_some(MeshAsset {
        path: text(&file, at + 24)?,
        guid: file.guid(),
        asset: file.object_guid(0)?,
        resource: wide(&file, at + 64),
        lod_group: file.imported(at + 56)?,
        materials,
    })
}

#[test]
fn the_games_mesh_assets_can_be_made_again_from_nothing() {
    let Some(store) = store() else { return };
    let files: Vec<_> = store.index.entries.iter().filter(|e| store.kind(e) == kinds::EBX && store.class(e) == "RigidMeshAsset").collect();
    // what every object says; where its lists are in the file means nothing
    let meaning = |raw: &[u8]| { let file = Draft::parse(raw).unwrap(); (0..file.len()).map(|i| says(&file, i).unwrap()).collect::<Vec<_>>() };
    let results: Vec<(bool, bool, bool)> = files.par_iter().filter_map(|entry| {
        let raw = store.read(entry).ok()?;
        let asset = mesh(&raw)?;
        let made = asset.asset().unwrap();
        let is_simple = asset.materials.iter().all(|m| m.shading.choices.is_empty() && m.shading.values.is_empty());
        Some((is_simple, made == raw, meaning(&made) == meaning(&raw)))
    }).collect();
    let share = |of: Vec<bool>| 100 * of.iter().filter(|same| **same).count() / of.len();
    let to_the_byte = share(results.iter().filter(|r| r.0).map(|r| r.1).collect());
    let simple = share(results.iter().filter(|r| r.0).map(|r| r.2).collect());
    let with_values = share(results.iter().filter(|r| !r.0).map(|r| r.2).collect());
    println!("of {}: {to_the_byte}% of the simple ones the same to the byte, {simple}% say the same, and {with_values}% of those with values or choices", results.len());
    // the others cast no shadow, are drawn at another distance, and such
    assert!(to_the_byte > 80 && simple > 80 && with_values > 80);
}

#[test]
fn the_games_texture_assets_can_be_made_again_from_nothing() {
    let Some(store) = store() else { return };
    let one_in = 10;
    let files: Vec<_> = store.index.entries.iter().filter(|e| store.kind(e) == kinds::EBX && store.class(e) == "TextureAsset").step_by(one_in).collect();
    let different = files.par_iter().filter(|e| {
        let raw = store.read(e).unwrap();
        let file = Draft::parse(&raw).unwrap();
        let at = file.at(0).unwrap();
        let made = material::texture_asset(&text(&file, at + 24).unwrap(), file.guid(), file.object_guid(0).unwrap(), wide(&file, at + 32));
        made.unwrap() != raw
    });
    assert_eq!(different.count(), 0, "of {}", files.len());
}

#[test]
fn a_textures_file_is_the_same_as_the_games_when_its_pixels_are_all_in_the_bundle() {
    let Some(store) = store() else { return };
    let table = store.archive.tables().into_iter().find(|p| p.ends_with("mp_ridge.toc")).unwrap();
    let table = Toc::open(&table).unwrap();
    let (mut same, mut all) = (0, 0);
    for row in table.bundles.iter().filter(|b| b.name.contains("mp_ridge/")) {
        let bundle = table.bundle(&store.archive, row).unwrap();
        for item in bundle.items.iter().filter(|i| i.resource == kinds::resource(kinds::TEXTURE).flatten()) {
            let raw = store.archive.read(item.place).unwrap();
            let Ok(texture) = Texture::parse(&raw) else { continue };
            let whole = bundle.chunks.iter().any(|c| c.guid == texture.chunk && c.start == 0);
            if !whole || texture.slices != 1 { continue }
            let group: String = raw[120..136].iter().take_while(|b| **b != 0).map(|b| *b as char).collect();
            all += 1;
            let made = texture.header(&item.name, &group);
            // the game packs its pixels, so where its mips start is different
            let (packed, flag) = (8, 20);
            same += usize::from(made[packed..flag] == raw[packed..flag] && made[flag + 2..] == raw[flag + 2..]);
        }
    }
    println!("{same} of {all} the same to the byte");
    assert!(same * 100 > all * 95);
}

#[test]
fn a_new_texture_shows_its_picture() {
    let colour = Rgba([200, 90, 30, 80]);
    let (texture, data) = Texture::new(&RgbaImage::from_pixel(60, 30, colour), true, [3; 16]).unwrap();
    assert_eq!((texture.width, texture.height, texture.mips.len()), (64, 32, 7), "sides become powers of two");
    let back = Texture::parse(&texture.header("a/b", "Group")).unwrap();
    let pixel = back.picture(&data, 0).unwrap().get_pixel(5, 5).0;
    assert!(pixel.iter().zip(colour.0).all(|(a, b)| a.abs_diff(b) < 4), "{pixel:?}");
}
