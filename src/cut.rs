//! Take objects out of a level's files, with all that is connected to them.
use std::collections::HashSet;

use crate::archive::Guid;
use crate::ebx_write::Draft;
use crate::Result;

const REFERENCE_SIZE: usize = 8;
/// Where a file that places objects lists its connections, and how large each
/// is. A connection starts with the two objects that it is between.
const CONNECTIONS: [(usize, usize); 3] = [(40, 32), (48, 24), (64, 32)];
const OBJECTS_AT: usize = 72;
/// Where an object that places another file refers to it.
pub const BLUEPRINT_AT: usize = 104;
const LAYERS: [&str; 2] = ["LayerReferenceObjectData", "ProceduralLayerReferenceObjectData"];

/// What was taken out so far, from any file.
#[derive(Default)]
pub struct Cut {
    layers: HashSet<Guid>,
    objects: HashSet<(Guid, Guid)>,
}

impl Cut {
    /// Take the objects out of a file that `is_unwanted` picks by number.
    /// Returns how many that were.
    pub fn take(&mut self, file: &mut Draft, is_unwanted: &dyn Fn(&Draft, usize) -> bool) -> Result<usize> {
        let mut places = HashSet::new();
        for object in (1..file.len()).filter(|&object| is_unwanted(file, object)) {
            let at = file.at(object)?;
            places.insert(at);
            if let Some(guid) = file.object_guid(object) {
                self.objects.insert((file.guid(), guid));
            }
            let is_layer = file.kind(object).is_some_and(|kind| LAYERS.contains(&&*kind.name));
            if let Some((layer, _)) = file.imported(at + BLUEPRINT_AT).filter(|_| is_layer) {
                self.layers.insert(layer);
            }
        }
        self.clean(file, &places)?;
        Ok(places.len())
    }

    /// Take out what is connected to things that other files lost.
    pub fn disconnect(&self, file: &mut Draft) -> Result<()> {
        self.clean(file, &HashSet::new())
    }

    fn clean(&self, file: &mut Draft, places: &HashSet<usize>) -> Result<()> {
        let is_there = |file: &Draft, at: usize| match file.imported(at) {
            Some(object) => !self.layers.contains(&object.0) && !self.objects.contains(&object),
            None => file.target(at).is_none_or(|target| !places.contains(&target)),
        };
        let main = file.at(0)?;
        file.keep_rows(main + OBJECTS_AT, REFERENCE_SIZE, &is_there)?;
        for (at, size) in CONNECTIONS {
            file.keep_rows(main + at, size, &|file, row| is_there(file, row) && is_there(file, row + REFERENCE_SIZE))?;
        }
        Ok(())
    }

    /// How many connections a file has to things that are gone.
    pub fn loose_ends(&self, file: &Draft) -> Result<usize> {
        let is_gone = |at: usize| file.imported(at).is_some_and(|object| self.layers.contains(&object.0) || self.objects.contains(&object));
        let main = file.at(0)?;
        let mut count = 0;
        for (at, size) in CONNECTIONS.into_iter().chain([(OBJECTS_AT, REFERENCE_SIZE)]) {
            let (start, rows) = file.list(main + at)?;
            count += (0..rows).filter(|row| is_gone(start + row * size) || (size > REFERENCE_SIZE && is_gone(start + row * size + REFERENCE_SIZE))).count();
        }
        Ok(count)
    }
}
