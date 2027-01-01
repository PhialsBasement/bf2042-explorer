//! The game's type names and layouts, from Kingston.json.
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::{archive::Guid, bytes};

static DUMP: &[u8] = include_bytes!("../data/Kingston.json");
const BASE_LIMIT: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Dump {
    classes: Vec<Type>,
    enums: Vec<Type>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Type {
    pub name: String,
    guid: String,
    #[serde(default)]
    base: String,
    #[serde(default)]
    pub size: usize,
    #[serde(default)]
    pub alignment: usize,
    #[serde(default)]
    flags: Vec<String>,
    #[serde(default)]
    fields: Vec<Field>,
    #[serde(default)]
    value_keys: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Field {
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: String,
    pub array: bool,
    pub offset: usize,
    pub hash: String,
}

impl Type {
    pub fn guid(&self) -> Option<Guid> {
        bytes::from_hex(&self.guid)?.try_into().ok()
    }

    pub fn is_struct(&self) -> bool {
        self.flags == ["Struct"]
    }

    pub fn is_enum(&self) -> bool {
        self.value_keys.is_some()
    }

    pub fn label(&self, value: i32) -> Option<&str> {
        self.value_keys.as_ref()?.get(&value.to_string()).map(String::as_str)
    }
}

pub struct Types {
    all: Vec<Type>,
    by_guid: HashMap<Guid, usize>,
    by_name: HashMap<String, usize>,
}

impl Types {
    pub fn get() -> &'static Types {
        static TYPES: OnceLock<Types> = OnceLock::new();
        TYPES.get_or_init(Types::load)
    }

    fn load() -> Types {
        // the dump is compiled in, so a bad one is a build mistake
        let dump: Dump = serde_json::from_slice(DUMP).expect("Kingston.json is damaged");
        let all: Vec<Type> = dump.classes.into_iter().chain(dump.enums).collect();
        let (mut by_guid, mut by_name) = (HashMap::new(), HashMap::new());
        for (i, kind) in all.iter().enumerate() {
            by_name.insert(kind.name.clone(), i);
            if let Some(guid) = bytes::from_hex(&kind.guid).and_then(|g| g.try_into().ok()) {
                by_guid.insert(guid, i);
            }
        }
        Types { all, by_guid, by_name }
    }

    pub fn by_guid(&self, guid: &Guid) -> Option<&Type> {
        self.by_guid.get(guid).map(|&i| &self.all[i])
    }

    pub fn by_name(&self, name: &str) -> Option<&Type> {
        self.by_name.get(name).map(|&i| &self.all[i])
    }

    /// Every field, inherited ones first.
    pub fn fields<'a>(&'a self, of: &'a Type) -> Vec<&'a Field> {
        let mut chain = vec![of];
        while let Some(base) = chain.last().and_then(|t| self.by_name(&t.base)) {
            if chain.len() > BASE_LIMIT || chain.iter().any(|t| std::ptr::eq(*t, base)) {
                break;
            }
            chain.push(base);
        }
        chain.iter().rev().flat_map(|t| &t.fields).collect()
    }
}
