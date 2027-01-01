//! Write a new table from nothing: the file that lists a map's bundles and
//! loose chunks, and where in the archives each is.
//!
//! It starts with fifteen numbers that say where its parts are. The game
//! finds a bundle or chunk by hash, so their order in the file is ours to
//! choose, as long as the lookup list in front of them leads there.
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashSet};

use crate::archive::{Guid, Location, BUNDLE_ROW, SIGNATURE_SIZE};
use crate::overlay::{self, PlacedBundle};
use crate::{Error, Result};

const HEAD_WORDS: usize = 15;
const WORD: usize = 4;
const PRIME: u32 = 0x0100_0193;
const START: u32 = 0x811c_9dc5;
const NAME_ALIGNMENT: usize = 8;
/// What the head always says in its twelfth number.
const PLACE_KIND: u32 = 4;
/// Marks a chunk that the table places itself.
const CHUNK_FLAG: u32 = 0x0100_0000;
const PLACE_WORDS: usize = 3;
const CHUNK_ROW: usize = 20;
/// No list in the game needs more than a few hundred.
const SEED_LIMIT: u32 = 1 << 24;
const EMPTY: i32 = -1;

/// The hash that tables are looked up by. A seed takes the start's place.
pub fn hash(key: &[u8], seed: u32) -> u32 {
    let start = if seed == 0 { START } else { seed };
    let step = |hash: u32, byte: &u8| hash.wrapping_mul(PRIME) ^ (*byte as i8 as i32 as u32);
    key.iter().fold(start, step) % PRIME
}

/// Where a lookup list says a key is: at once, or by a second hash.
pub fn find(list: &[i32], key: &[u8]) -> Option<usize> {
    let count = u32::try_from(list.len()).ok().filter(|count| *count > 0)?;
    let entry = list[(hash(key, 0) % count) as usize];
    Some(if entry < 0 { (-1 - entry) as usize } else { (hash(key, entry as u32) % count) as usize })
}

/// A lookup list for these keys, and which place each key gets.
fn arrange(keys: &[Vec<u8>]) -> Result<(Vec<i32>, Vec<usize>)> {
    let count = keys.len();
    if keys.iter().collect::<HashSet<_>>().len() < count {
        return Err(Error::new("two entries of a table have the same name"));
    }
    let place = |key: &[u8], seed: u32| hash(key, seed) as usize % count;
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); count];
    keys.iter().enumerate().for_each(|(number, key)| groups[place(key, 0)].push(number));
    // the largest groups first, while there is the most room
    let mut order: Vec<usize> = (0..count).filter(|&group| !groups[group].is_empty()).collect();
    order.sort_by_key(|&group| Reverse(groups[group].len()));

    let (mut list, mut places, mut taken) = (vec![EMPTY; count], vec![0; count], vec![false; count]);
    let mut free = 0;
    for group in order {
        let members = &groups[group];
        if let [only] = members[..] {
            while taken[free] {
                free += 1;
            }
            (taken[free], places[only], list[group]) = (true, free, -1 - free as i32);
            continue;
        }
        let fits = |seed: u32| {
            let mut spots: Vec<usize> = members.iter().map(|&key| place(&keys[key], seed)).collect();
            let chosen = spots.clone();
            spots.sort();
            (spots.windows(2).all(|two| two[0] != two[1]) && spots.iter().all(|&spot| !taken[spot])).then_some(chosen)
        };
        let found = (1..SEED_LIMIT).find_map(|seed| Some((seed, fits(seed)?)));
        let (seed, spots) = found.ok_or_else(|| Error::new("a table's names cannot be told apart by their hashes"))?;
        list[group] = seed as i32;
        for (&key, spot) in members.iter().zip(spots) {
            (taken[spot], places[key]) = (true, spot);
        }
    }
    Ok((list, places))
}

/// Names as bits: letters that are used more take fewer.
#[derive(Default)]
struct Names {
    bits: Vec<bool>,
    /// Two numbers for each node: a node, or a letter below zero.
    tree: Vec<i32>,
    codes: BTreeMap<u8, Vec<bool>>,
}

impl Names {
    fn new<'a>(names: impl Iterator<Item = &'a str>) -> Names {
        let mut uses: BTreeMap<u8, u64> = BTreeMap::new();
        for name in names {
            name.bytes().chain([0]).for_each(|letter| *uses.entry(letter).or_default() += 1);
        }
        let mut out = Names::default();
        if uses.is_empty() {
            return out;
        }
        // a tree needs two letters, even if just one is used
        if uses.len() == 1 {
            uses.insert(b' ', 0);
        }
        let mut heap: BinaryHeap<Reverse<(u64, i32)>> = uses.iter().map(|(&letter, &count)| Reverse((count, -1 - i32::from(letter)))).collect();
        while let (Some(Reverse(a)), Some(Reverse(b))) = (heap.pop(), heap.pop()) {
            let node = (out.tree.len() / 2) as i32;
            out.tree.extend([a.1, b.1]);
            if heap.is_empty() {
                out.spell(node, Vec::new());
                return out;
            }
            heap.push(Reverse((a.0 + b.0, node)));
        }
        out
    }

    fn spell(&mut self, node: i32, code: Vec<bool>) {
        if node < 0 {
            self.codes.insert((-1 - node) as u8, code);
            return;
        }
        for side in [false, true] {
            let next = self.tree[2 * node as usize + usize::from(side)];
            self.spell(next, [code.as_slice(), &[side]].concat());
        }
    }

    /// Add a name; returns the bit it starts at.
    fn add(&mut self, name: &str) -> u32 {
        let start = self.bits.len() as u32;
        for letter in name.bytes().chain([0]) {
            self.bits.extend(&self.codes[&letter]);
        }
        start
    }

    fn words(&self) -> Vec<u32> {
        let word = |bits: &[bool]| bits.iter().enumerate().fold(0, |word, (i, bit)| word | u32::from(*bit) << i);
        self.bits.chunks(32).map(word).collect()
    }
}

/// A table with these bundles and chunks. `signature` is what any table of
/// the game starts with.
pub fn build(signature: &[u8], bundles: &[PlacedBundle], chunks: &[(Guid, Location)]) -> Result<Vec<u8>> {
    if signature.len() != SIGNATURE_SIZE {
        return Err(Error::new("a table's signature has the wrong size"));
    }
    if chunks.len() * PLACE_WORDS >= CHUNK_FLAG as usize {
        return Err(Error::new("a table has too many chunks"));
    }
    let names: Vec<Vec<u8>> = bundles.iter().map(|b| b.name.to_ascii_lowercase().into_bytes()).collect();
    let ids: Vec<Vec<u8>> = chunks.iter().map(|(guid, _)| guid.to_vec()).collect();
    let (bundle_list, bundle_places) = arrange(&names)?;
    let (chunk_list, chunk_places) = arrange(&ids)?;

    let mut spelled = Names::new(bundles.iter().map(|b| b.name.as_str()));
    let starts: Vec<u32> = bundles.iter().map(|b| spelled.add(&b.name)).collect();
    let words = spelled.words();

    let rows_at = (WORD * (HEAD_WORDS + bundles.len())).next_multiple_of(NAME_ALIGNMENT);
    let chunk_list_at = rows_at + BUNDLE_ROW * bundles.len();
    let ids_at = chunk_list_at + WORD * chunks.len();
    let chunk_places_at = (ids_at + CHUNK_ROW * chunks.len()).next_multiple_of(NAME_ALIGNMENT);
    let names_at = chunk_places_at + WORD * PLACE_WORDS * chunks.len();
    let tree_at = names_at + WORD * words.len();
    let end = tree_at + WORD * spelled.tree.len();
    let head = [
        WORD * HEAD_WORDS, rows_at, bundles.len(), chunk_list_at, ids_at, chunks.len(), chunk_places_at, chunk_places_at,
        names_at, chunk_places_at, PLACE_WORDS * chunks.len(), PLACE_KIND as usize, words.len(), spelled.tree.len(), tree_at,
    ];

    let mut out = vec![0; end];
    let mut put = |at: usize, values: &[u32]| {
        let data: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
        out[at..at + data.len()].copy_from_slice(&data);
    };
    let unsigned = |list: &[i32]| list.iter().map(|v| *v as u32).collect::<Vec<u32>>();
    put(0, &head.map(|v| v as u32));
    put(WORD * HEAD_WORDS, &unsigned(&bundle_list));
    put(chunk_list_at, &unsigned(&chunk_list));
    put(names_at, &words);
    put(tree_at, &unsigned(&spelled.tree));

    let mut contents = Vec::new();
    for ((bundle, start), place) in bundles.iter().zip(starts).zip(bundle_places) {
        let data = overlay::contents(&bundle.places);
        let at = (end + contents.len()) as u64;
        let size = overlay::flagged_size(&data)?;
        put(rows_at + BUNDLE_ROW * place, &[start, size, (at >> 32) as u32, at as u32]);
        contents.extend(data);
    }
    for (((_, location), id), place) in chunks.iter().zip(&ids).zip(chunk_places) {
        let row = ids_at + CHUNK_ROW * place;
        // an id is hashed as it is, but written back to front
        let id: Vec<u32> = id.rchunks(WORD).map(|w| w.iter().rev().fold(0, |word, byte| word << 8 | u32::from(*byte))).collect();
        put(row, &id);
        put(row + 16, &[CHUNK_FLAG | (PLACE_WORDS * place) as u32]);
        put(chunk_places_at + WORD * PLACE_WORDS * place, &[location.cas, location.offset, location.size]);
    }
    Ok([signature, &out, &contents].concat())
}
