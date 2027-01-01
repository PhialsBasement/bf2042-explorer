# A whole city as a map

Turns your own installed copy of *GTA Vice City Nextgen Edition* into a folder
that `bf2042-map` makes a map from: models, collision, pictures and a plan, with
water, lights, ladders, parked cars and zones beside it.

**No game files are in here.** You need your own copy of both games, and what
this writes is for you alone: never publish it.

It needs Linux, [Rust](https://rustup.rs), a C compiler and zlib. Run it here:

```sh
cargo run --release --bin city -- VICE_CITY_FOLDER OUT
```

It takes some 15 seconds and 4 GB of disk. Then put these beside `OUT/map.json`,
which are yours to choose:

- `sky.hdr`, the picture of the sky. The main README says where to get one.
- `minimap.png`, `pin.png`, `small.png`, `large.png` and `loading.png`, in the
  sizes the main README lists. Or take `minimap` and `menu` out of `map.json`.
- `quandalia.svg` and `tungtungania.svg`, the flags of its two factions. Or take
  `factions` out, for the US and RU.

Now make the map and install it, from the explorer's folder:

```sh
cargo run --release --bin bf2042-map -- OUT/map.json
cargo run --release --bin bf2042-overlays
```

## Only a part of it

`city VICE_CITY_FOLDER OUT [PART...]` makes only the parts you name: `pictures`,
`models`, `solids`, `plan` or `data`. Without one it makes all, and removes files
of earlier runs that nothing uses any more. `like=TEXT` writes only models and
solids with that text in their name.

`city-look` checks a folder and draws views of it. `src/bin/city-look.rs` starts
with how to use it.

## Where things are

- `readers/`: C readers of the game's files, from `vi-vicecity` by the same author.
- `src/archive.rs`, `source.rs`, `places.rs`: what the source holds.
- `src/grid.rs`, `shape.rs`, `solid.rs`: axes, cutting and simpler levels.
- `src/look.rs`, `pictures.rs`: materials and pictures.
- `src/glb.rs`, `areas.rs`, `convert.rs`, `data.rs`: what is written.
- `src/spots.json`, `plan.json`: our own choice of bases, flags, name and sun.

This example is under the GNU GPL 3, see `readers/LICENSE`.
