//! Checks for files put together from objects of others.
use crate::store;
use bf2042_explorer::{assemble::{says, Assembly, Pick}, ebx_new::NewFile, ebx_write::Draft};

/// Files of many kinds: whole levels, rules with wires, a sky, a menu's records.
const FILES: [&str; 8] = [
    "season01/game/levels/mp_ridge/conquestsmall0",
    "game/levels/flow/flow_startuplevel/flow_startuplevel",
    "season01/game/levels/mp_ridge/mp_ridge",
    "season01/game/levels/mp_ridge/lighting/ve_mp_ridge_01_base",
    "gamemodes/shared/level/gmo_hq",
    "gamemodes/conquest/level/gm_conquest",
    "cinematics/gameopening/ve_rtc_go_s020_10_echoswap_base",
    "common/ui/static/metadata/uileveldescriptionmetadata",
];

#[test]
fn a_file_put_together_from_all_objects_of_another_says_the_same() {
    let Some(store) = store() else { return };
    for path in FILES {
        let raw = store.read(&store.index.entries[store.find(path, "ebx").unwrap()]).unwrap();
        let from = Draft::parse(&raw).unwrap();
        let picks: Vec<Pick> = (0..from.len()).map(|object| Pick { from: &from, object, guid: from.object_guid(object) }).collect();
        let mut file = NewFile::new(from.guid());
        Assembly::default().add_all(&mut file, 0, &picks).unwrap();
        let new = Draft::parse(&file.to_bytes().unwrap()).unwrap();
        assert_eq!(new.len(), from.len(), "{path}");
        for object in 0..from.len() {
            assert_eq!(says(&new, object).unwrap(), says(&from, object).unwrap(), "{path}, object {object}");
            assert_eq!(new.object_guid(object), from.object_guid(object), "{path}, object {object}");
        }
        let types = |file: &Draft| file.types().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(types(&new), types(&from), "{path} names the same types");
        assert_eq!(new.type_count(), from.type_count(), "{path}");
    }
}
