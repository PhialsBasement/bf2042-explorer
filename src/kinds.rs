//! Readable names for the game's resource types.
pub const EBX: &str = "ebx";
pub const CHUNK: &str = "chunk";
pub const STARTUP: &str = "startup file";
pub const TEXTURE: &str = "texture";
pub const MESH: &str = "mesh";
pub const SOUND: &str = "sound";

const NAMES: [(u32, &str); 23] = [
    (0x6bde20ba, TEXTURE),
    (0x49b156d4, MESH),
    (0xb2c465f6, SOUND),
    (0x89983f10, "svg"),
    (0x0e2b02f7, "shader bytecode"),
    (0x36f3f2c0, "shader database"),
    (0x42af5937, "shader state"),
    (0x2fec6526, "shader state id"),
    (0x41759364, "physics"),
    (0x7dd4cc89, "bone script"),
    (0x51a3c853, "animation"),
    (0x063994c5, "font"),
    (0x70c5cb3e, "enlighten"),
    (0x30b4a553, "occluder mesh"),
    (0x85ac783d, "cloth"),
    (0x85ea8656, "cloth wrapping"),
    (0xc4841a63, "hair"),
    (0x8c8d0a22, "hair binding"),
    (0x41cbc351, "destruction"),
    (0x22fe8ac8, "terrain tree"),
    (0x1ca38e06, "terrain"),
    (0x15e1f32e, "terrain decals"),
    (0x0deafe10, "light profile"),
];

/// None is EBX, the game's data files.
pub fn name(resource: Option<u32>) -> String {
    let Some(code) = resource else { return EBX.to_owned() };
    NAMES
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, name)| (*name).to_owned())
        .unwrap_or_else(|| format!("res {code:08x}"))
}

/// The file extension raw exports use for a kind.
pub fn extension(kind: &str) -> String {
    kind.replace(' ', "_")
}

/// What `name` was given, from an extension: an EBX file has no type.
pub fn resource(extension: &str) -> Option<Option<u32>> {
    if extension == EBX {
        return Some(None);
    }
    if let Some(code) = extension.strip_prefix("res_") {
        return u32::from_str_radix(code, 16).ok().map(Some);
    }
    NAMES.iter().find(|(_, name)| self::extension(name) == extension).map(|(code, _)| Some(*code))
}
