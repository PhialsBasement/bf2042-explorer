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

It takes some 15 seconds and 4 GB of disk. It writes two plans for the same
city: `OUT/map.json` for Conquest, and `OUT/breakthrough.json` for Breakthrough
from the beach to the airport. Then put these beside them, which are yours to
choose:

- `sky.hdr`, the picture of the sky. The main README says where to get one.
- `minimap.png`, `pin.png`, `small.png`, `large.png` and `loading.png`, in the
  sizes the main README lists. Or take `minimap` and `menu` out of the plans.

The two factions come with it: their flags, soldiers and briefings are in
`factions/`, which is copied to `OUT`. Its README names the author of one of the
models, whom you have to name too if you share a map or video with it. Their bots
have American names until you give them `names`, as the main README explains. For
the US and RU, take `factions` out of `map.json`; Breakthrough needs them.

Now make the maps and install them, from the explorer's folder. Each takes some
two minutes and 4 GB more, and you can leave one out:

```sh
cargo run --release --bin bf2042-map -- OUT/map.json
cargo run --release --bin bf2042-map -- OUT/breakthrough.json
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
- `src/push.json`: the bases and sectors for Breakthrough.

The code of this example is under the GNU GPL 3, see `readers/LICENSE`. The files in
`factions/` are not, see the README there.
