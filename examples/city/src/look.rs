//! What a surface looks like: its pictures, and the kind of material that it needs.
use crate::pictures::{Ask, Picture, Pictures};
use crate::source::Shader;

/// A solid material whose picture has more holes than this is cut out, as the source's game drops them there too: grass, fences.
const HOLES: f32 = 0.05;
/// Fewer holes than this in a material that is meant to have some are no reason to cut it out.
const NO_HOLES: f32 = 0.002;
/// A see-through picture with less than this between clear and solid is a fence, not glass.
const HARDLY_SOFT: f32 = 0.02;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Kind {
    Solid,
    Cutout,
    Leaves,
    Glow,
    Glass,
    Decal,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Kind::Solid => "solid",
            Kind::Cutout => "cutout",
            Kind::Leaves => "leaves",
            Kind::Glow => "glow",
            Kind::Glass => "glass",
            Kind::Decal => "decal",
        }
    }
}

/// Two materials with the same look are one.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Look {
    pub kind: Kind,
    /// Files in `pictures/`. The source names no colour picture for some, or one that is nowhere.
    pub colour: Option<String>,
    pub normal: Option<String>,
    pub shine: Option<String>,
    pub glow: Option<String>,
}

fn gives_light(shader: &Shader) -> bool {
    shader.file.contains("emissive")
}

fn kind_of(shader: &Shader, colour: Option<&Picture>) -> Kind {
    let (holes, soft) = colour.map_or((0.0, 0.0), |p| (p.holes, p.soft));
    if shader.bucket == 2 || shader.file.contains("decal") {
        return Kind::Decal;
    }
    if shader.file.contains("glass") {
        return Kind::Glass;
    }
    if gives_light(shader) {
        return if holes > HOLES { Kind::Cutout } else { Kind::Glow };
    }
    if shader.file.contains("trees") {
        return if holes > NO_HOLES { Kind::Leaves } else { Kind::Solid };
    }
    if shader.bucket == 1 && soft > HARDLY_SOFT {
        return Kind::Glass;
    }
    let is_meant_to = shader.bucket == 1 || shader.bucket == 3 || shader.file.contains("cutout");
    if holes > if is_meant_to { NO_HOLES } else { HOLES } {
        return Kind::Cutout;
    }
    Kind::Solid
}

/// The pictures that a model's material asks for.
pub fn asks<'a>(dictionary: &'a str, shader: &'a Shader) -> impl Iterator<Item = Ask> + 'a {
    let names = [&shader.colour, &shader.bump, &shader.shine];
    names.into_iter().filter(|name| !name.is_empty()).map(|name| (dictionary.to_string(), name.clone()))
}

impl Look {
    pub fn of(dictionary: &str, shader: &Shader, pictures: &Pictures) -> Look {
        let file = |name: &str| pictures.find(dictionary, name).map(|p| p.file.clone());
        let kind = kind_of(shader, pictures.find(dictionary, &shader.colour));
        let colour = pictures.colour(dictionary, &shader.colour).map(|p| p.file.clone());
        // Letters of light are cut out and still give light.
        let glow = if gives_light(shader) { colour.clone() } else { None };
        Look { kind, colour, normal: file(&shader.bump), shine: file(&shader.shine), glow }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shader(file: &str, bucket: u8) -> Shader {
        Shader { file: file.into(), bucket, colour: "x".into(), bump: String::new(), shine: String::new() }
    }

    fn picture(holes: f32, soft: f32) -> Picture {
        Picture { file: "x.png".into(), holes, soft }
    }

    #[test]
    fn the_picture_decides_whether_a_surface_is_cut_out() {
        let (fence, wall) = (picture(0.6, 0.01), picture(0.0, 0.0));
        assert_eq!(kind_of(&shader("gta_default", 0), Some(&fence)), Kind::Cutout);
        assert_eq!(kind_of(&shader("gta_cutout_fence", 3), Some(&wall)), Kind::Solid);
        assert_eq!(kind_of(&shader("gta_trees", 3), Some(&fence)), Kind::Leaves);
    }

    #[test]
    fn letters_of_light_are_cut_out() {
        assert_eq!(kind_of(&shader("gta_emissive", 5), Some(&picture(0.8, 0.1))), Kind::Cutout);
        assert_eq!(kind_of(&shader("gta_emissive", 5), Some(&picture(0.0, 0.0))), Kind::Glow);
    }

    #[test]
    fn a_see_through_surface_is_glass_only_when_its_picture_is_soft() {
        assert_eq!(kind_of(&shader("gta_default", 1), Some(&picture(0.5, 0.4))), Kind::Glass);
        assert_eq!(kind_of(&shader("gta_default", 1), Some(&picture(0.5, 0.0))), Kind::Cutout);
    }
}
