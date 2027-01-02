# BF2042 Explorer

![Tung Tung Tung Sahur, crouched in a warehouse, aiming a shotgun](docs/sahur.jpg)

*RYAD F. Komarova, Russian Naval Infantry, moments after winning the gunfight.
A custom animated model, running in the real game.*

Browse, search, preview and export everything in Battlefield 2042's archives.
The window only reads the game folder; overlays are written only to its `Mods` folder.

Download it for Windows or Linux from the
[releases page](https://github.com/PhialsBasement/bf2042-explorer/releases) or
[Nexus Mods](https://www.nexusmods.com/battlefield2042/mods/11), or build it:

    cargo run --release
    cargo run --release -- charlie_body_01      # open with a search

| Program | Does |
| --- | --- |
| `bf2042-explorer` | the window: searches, shows and exports the game's files |
| `bf2042-overlays` | [installs your mods](#mods) |
| `bf2042-map` | [makes a new map](#making-a-map) from a plan, with paths for bots |
| `bf2042-scripting` | [lets match scripts run](#match-scripts-on-the-games-own-maps) in modes of the game's own maps |

Making maps and the scripting mod has only been tried on Linux so far.

The first start indexes the whole game (about 30 seconds). After that it opens
at once, and indexes again only when the game changes.

| File | Preview | Export |
| --- | --- | --- |
| Texture | picture, slices, alpha | PNG and DDS |
| Mesh | 3D, levels of detail, sections, wireframe | GLB (no skeleton yet) |
| Sound | clips with a player | WAV |
| EBX data | values with real names, clickable references | text |
| `initfs` startup files | text | as they are |
| Anything else | bytes | raw |

Search matches every word against paths and types. Data chunks have no names,
so they show only by id (8 or more hex digits) or by picking the `chunk` kind.

## Needs

- To build it: Rust, from https://rustup.rs
- For sounds, `vgmstream-cli` in a folder named `bin` next to the program or here, from
  https://github.com/vgmstream/vgmstream/releases
- The startup files are encrypted. Their key is found by itself: `dinput8.dll` saves it to
  the game's folder the first time the game runs with `BF2042_MODS=1`, and an unwrapped
  game program works too. Until then everything else opens and only `initfs` is missing.
- The game is found through Steam. Set `BF2042_DIR` to use another copy.

## Mods

1. Put each mod in a folder of its own in the game's `Overlays` folder.
2. Close the game and run `bf2042-overlays`, or from here
   `cargo run --release --bin bf2042-overlays`.
3. Start the game, with `BF2042_MODS=1` in its `bf2042.cfg`.

Mods need the DLL and private server from
[Preservation_2042](https://github.com/PhialsBasement/Preservation_2042). Keep
them off EA's official servers. This is two mods at once, new soldiers and a
repainted map:

![Tung Tung Tung Sahur fallen on the gravel of Exposure, among hot pink grass](docs/vice-city.jpg)

Name files the way the explorer exports them:

    Overlays/vice-city/common/artassets/.../t_rdg_grass_01_cs.png

| File | Does |
| --- | --- |
| `<path>.png` | repaints a texture, from a picture of any size |
| `<path>.<kind>`, such as `.mesh` or `.ebx` | replaces the file's raw bytes |
| `chunks/<2 digits>/<id>.chunk` | replaces a data chunk |

Mods stack in the order of their names. When two change the same file the last one
wins, and the command says so. Start a folder's name with `_` to turn a mod off. With
none left, the command puts the game back to normal. Close the game before running it.

The originals are never changed. `src/stack.rs` gathers the mods and `src/overlay.rs`
writes these to the game's `Mods` folder:

- new archives with the new data, uncompressed;
- copies of the tables that name those files, pointing at them;
- a copy of `cas.digest`, the game's list of archives, with the new ones on it.

`dinput8.dll` from [Preservation_2042](https://github.com/PhialsBasement/Preservation_2042) serves them with `BF2042_MODS=1`, and has the game
accept tables whose signature no longer matches.

Models come in as rigged `.glb` files (`src/model.rs`), are posed onto the game's
skeleton by bone name (`src/skeleton.rs`) and written into an existing mesh
(`src/mesh_write.rs`). They may only use bones the replaced mesh used. Two examples
make the mods above:

    cargo run --release --example pink_grass
    cargo run --release --example sahur

Models, data files and chunks can be of any size, up to 256 MB each. A PNG is fitted to
the size of the texture it replaces, and works for BC3 and BC7 textures with one slice.

## Checks

    cargo test --release                      # skips game checks if not installed
    cargo run --release --example sweep       # decode a large share of the game

Limits: bounded to what is installed, so voice clips of other languages are
missing. Animations, physics, shaders, fonts and SVG images show as bytes.

## Match scripts on the game's own maps

Outside of Portal the game's maps do not have the engine that match scripts run
on. This makes a mod that gives it to modes of one of them:

```sh
cargo run --release --bin bf2042-scripting -- mp_orbital conquest0 conquestsmall0
cargo run --release --bin bf2042-overlays
```

With the downloaded programs that is `bf2042-scripting mp_orbital conquest0`,
then `bf2042-overlays`. The server and everyone who plays need the mod. A map of
your own does without it: set `scripts` in its plan.

It can be made for Conquest, Breakthrough and Rush on the game's maps, but has
only been played in Conquest on Orbital. [How to write a
script](https://github.com/PhialsBasement/Preservation_2042/blob/main/scripting/README.md)
is in Preservation_2042.

## Making a map

![A soldier in a wingsuit gliding over the bay of a city by the sea, on a map made from a plan](docs/own-map.jpg)

*A whole city made from a plan, in the real game. [`examples/city`](examples/city)
converts it from your own copy of the game it comes from.*

A map is a plan in JSON: its name, mode, sun, a base for each team, and the
objects that stand on it. [`maps/empty/map.json`](maps/empty/map.json) is one
box in open air.

```sh
cargo run --release --bin bf2042-map -- maps/empty/map.json
cargo run --release --bin bf2042-overlays
```

With the downloaded programs that is `bf2042-map maps/empty/map.json`, then
`bf2042-overlays`. The map becomes a mod of its own in `Overlays`. The server
from Preservation_2042 lists it in the menu from v0.3.0 on, once it is started
again. Everyone who plays the map needs the mod.

- `name` is `MP_` and five letters. `mode` is `ConquestSmall0`, `Conquest0` or
  `Breakthrough0`. A map has one mode; for two, make two maps with the same
  title.
- An object's `shape` is a `box` (width, height and depth in metres) or a
  `model`, a `.glb` file beside the plan that `height` can scale. `picture` is
  a PNG for its surface.
- `scripts` set to `true` lets match scripts run on the map. It brings Portal's
  engine along, which makes the map larger. Scripts know its flags by the
  letter of their sector and their number in it, from `A1` to `J5`.
- `places` says where it stands, and `turn` how many degrees it is turned.
- `menu` has the `place` of the map in words and its pictures as PNG files: a
  `pin` on the world (128 by 96), a `small` and a `large` one (312 by 144 and
  1920 by 768), and one for `loading` (3440 by 1360). Without it the menu shows
  the stock map.
- `factions` are the two sides, in the order of the bases, in place of the US
  and RU. Each has an `id` in plain letters that stays the same, a `name`, a
  `short` one such as `US`, and an `emblem`: a square SVG file with plain
  colours. A `soldier` gives all of a side the same look: `bodies` are 1 to 5
  `.glb` models, the finest first, `arms` what players see of themselves, and
  `picture` the PNG for both. What it `carries` is a `model` on a `bone`. The
  bones have the game's names, such as `LeftArm`. Either both sides have a
  soldier or none. `names` is a JSON file with what its bots and squads are
  called. The game builds a bot's name as `first middle. last`, so `first`,
  `middle` and `last` are lists of texts, each with how likely it is. `rare` has
  whole names that few bots get, and `squads` those of squads. They are added to
  the game's own, which stay as they are. `briefing` is what its commander says
  before the round: a list of up to four parts, which are heard in order. Each
  has a `sound`, a WAV file of 16 bits with one channel at 48 kHz, and `text`,
  its subtitles. The game's commanders are at about -22 LUFS.
- `minimap` is a PNG of the whole world from above, 4096 by 4096, north up.
- `sea` has the `level` of the water in metres, and may have a `dry` place for
  rooms below it: the lowest x and z, and the highest.
- `sectors` are A to J, each with a `zone` (its corners as x and z) and 1 to 5
  `flags` (where one stands, and its `radius` in metres). A base may have a
  `zone` too. Zones need a terrain.
- A base's `vehicles` are the places for its `planes`, `helicopters`, `heavy`,
  `light` and `amphibious` ones, each with `at` and the way it is `facing` in
  degrees clockwise from the north. Aircraft appear in flight, so theirs are in
  the air. Without places all vehicles appear at the base itself. Making the map
  checks that each has room.
- A base's `limits` say how many vehicles its team can have at a time: `light`
  ones (cars, hovercraft and hoverbikes together) and `air_transport`. Without
  them it is what the game gives its small maps, 2 and 1, which is very little
  on a large map.
- In Breakthrough the second of the plan's `factions` attacks, and takes 1 to 7
  `sectors` in order. Zones of sectors that follow each other should share a
  border, as those of all the game's maps do. A sector can have a `name`. There
  are two `bases` for each sector, which are in use while it is fought for: the
  attackers' and then the defenders'. Only the first and the last base have a
  `zone`. The `limits` of a base count for its sector, and can also have
  `light_armor`, `heavy_armor`, `heavy_transport` (the IFVs), `air_combat`,
  `jets` and `utility`. Without them they are about what the game's maps have.
- `areas` are the parts of a large map that a program converts. The game loads
  each by itself. [`examples/city`](examples/city) makes them.
- `terrain` puts ground under everything, out of sight. The game needs it for
  the outlines of zones, and nothing may be below 0 then. It is written from
  nothing, with heights from the plan's own objects.
- `sky` is a `.hdr` scan of a whole sky beside the plan, 8192 by 4096 at most,
  and `sun` should be as high as the sun in it. The one of `maps/empty` is
  [Kloofendal 48d Partly Cloudy](https://polyhaven.com/a/kloofendal_48d_partly_cloudy_puresky)
  by Greg Zaal and Jarod Guest, CC0. It is too large to be here: save its 8K
  HDR as `maps/empty/sky.hdr`.

Bots get meshes of everywhere that soldiers, vehicles, large vehicles and
aircraft can go, worked out from all that is solid. Soldiers also get the walls
they can vault and the ledges they can climb or drop from. Making the map lists the
flags, bases and places for vehicles that each of them cannot get to from the
first base.

The level is written from nothing. With it come only files that every stock
map loads for a match, and the game's compiled shaders, animations and
materials, which cannot be made anew.

`cargo run --release --example check_writer` takes every data file of the game
apart, writes it again, and checks that it says the same.

## Licence

AGPL-3.0. No files of the game are included: everything is read from your own copy.
`data/Kingston.json` lists the names and layouts of the game's data types.
