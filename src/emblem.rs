//! Drawings for the game's interface, such as a faction's flag.
//! They are made from SVG files with plain colours.
use glam::Vec2;
use usvg::tiny_skia_path::{PathSegment, Point, Transform};
use usvg::{Node, Options, Paint, Resolvers, Tree};

use crate::{Error, Result};

/// The side of all the game's flags, in its own units.
const SIDE: f32 = 1024.0;
const COLOURED: u8 = 1;
const NO_COLOUR: u8 = 0;
/// Of a shape, where the game's flags only have zeros.
const UNUSED: usize = 40;
const SHAPES_LIMIT: usize = 1000;

/// A line of curves, each with two points that bend it.
struct Line {
    points: Vec<Vec2>,
    is_closed: bool,
}

struct Shape {
    colour: [u8; 4],
    lines: Vec<Line>,
}

fn bounds<'a>(points: impl Iterator<Item = &'a Vec2>) -> [f32; 4] {
    let (low, high) = points.fold((Vec2::MAX, Vec2::MIN), |(low, high), point| (low.min(*point), high.max(*point)));
    [low.x, low.y, high.x, high.y]
}

fn lines(path: &usvg::Path, to_flag: Transform) -> Vec<Line> {
    let place = |mut at: Point| {
        to_flag.map_point(&mut at);
        Vec2::new(at.x, at.y)
    };
    let mut out: Vec<Line> = Vec::new();
    for segment in path.data().segments() {
        if let PathSegment::MoveTo(at) = segment {
            out.push(Line { points: vec![place(at)], is_closed: false });
            continue;
        }
        let Some(line) = out.last_mut() else { continue };
        let (first, last) = (line.points[0], line.points[line.points.len() - 1]);
        let mut straight = |to: Vec2| line.points.extend([last.lerp(to, 1.0 / 3.0), last.lerp(to, 2.0 / 3.0), to]);
        match segment {
            PathSegment::MoveTo(_) => {}
            PathSegment::LineTo(to) => straight(place(to)),
            PathSegment::QuadTo(bend, to) => {
                let (bend, to) = (place(bend), place(to));
                line.points.extend([last.lerp(bend, 2.0 / 3.0), to.lerp(bend, 2.0 / 3.0), to]);
            }
            PathSegment::CubicTo(one, two, to) => line.points.extend([one, two, to].map(place)),
            PathSegment::Close => {
                if first != last {
                    straight(first);
                }
                line.is_closed = true;
            }
        }
    }
    out.retain(|line| line.points.len() > 1);
    out
}

fn add_shapes(group: &usvg::Group, to_flag: Transform, out: &mut Vec<Shape>) -> Result<()> {
    for node in group.children() {
        match node {
            Node::Group(group) => add_shapes(group, to_flag, out)?,
            Node::Path(path) => {
                let Some(fill) = path.fill().filter(|_| path.is_visible()) else {
                    return Err(Error::new("each shape of an emblem needs a filled colour"));
                };
                let Paint::Color(colour) = fill.paint() else {
                    return Err(Error::new("an emblem has plain colours only"));
                };
                let lines = lines(path, to_flag.pre_concat(path.abs_transform()));
                out.push(Shape { colour: [colour.red, colour.green, colour.blue, fill.opacity().to_u8()], lines });
            }
            _ => return Err(Error::new("an emblem has shapes only, no pictures or text")),
        }
    }
    Ok(())
}

/// The game's drawing of a square SVG file.
pub fn from_svg(text: &[u8]) -> Result<Vec<u8>> {
    let tree = Tree::from_data(text, &Options::default(), &Resolvers::default()).map_err(|e| Error::new(format!("no SVG: {e}")))?;
    let size = tree.size();
    if size.width() != size.height() {
        return Err(Error::new("an emblem has to be square"));
    }
    let scale = SIDE / size.width();
    let mut shapes = Vec::new();
    add_shapes(tree.root(), Transform::from_scale(scale, scale), &mut shapes)?;
    shapes.retain(|shape| !shape.lines.is_empty());
    if shapes.is_empty() || shapes.len() > SHAPES_LIMIT {
        return Err(Error::new(format!("an emblem has 1 to {SHAPES_LIMIT} shapes, and this has {}", shapes.len())));
    }
    Ok(write(&shapes))
}

fn write(shapes: &[Shape]) -> Vec<u8> {
    let mut out = Vec::new();
    let floats = |out: &mut Vec<u8>, all: &[f32]| out.extend(bytemuck::cast_slice::<f32, u8>(all));
    floats(&mut out, &[SIDE, SIDE]);
    out.extend((shapes.len() as u32).to_le_bytes());
    for shape in shapes {
        out.push(COLOURED);
        out.extend(shape.colour);
        // no line around it
        out.push(NO_COLOUR);
        let (opacity, line_width) = (1.0, 1.0);
        floats(&mut out, &[opacity, line_width]);
        out.extend([0; UNUSED]);
        out.push(1);
        floats(&mut out, &bounds(shape.lines.iter().flat_map(|line| &line.points)));
        out.extend((shape.lines.len() as u32).to_le_bytes());
        for line in &shape.lines {
            out.extend((line.points.len() as u32).to_le_bytes());
            line.points.iter().for_each(|point| floats(&mut out, &point.to_array()));
            out.push(u8::from(line.is_closed));
            floats(&mut out, &bounds(line.points.iter()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(inside: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 320">{inside}</svg>"#)
    }

    /// The first stripe of the game's own flag with this layout.
    #[test]
    fn a_drawing_has_the_layout_of_the_games_flags() {
        let text = square(r##"<path fill="#d52b1e" d="M0 0 H320 V160 H0 Z"/>"##);
        let data = from_svg(text.as_bytes()).unwrap();
        let float = |at: usize| f32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let number = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        assert_eq!((float(0), float(4), number(8)), (1024.0, 1024.0, 1));
        assert_eq!(data[12..18], [1, 0xd5, 0x2b, 0x1e, 0xff, 0]);
        assert_eq!((float(18), float(22), data[66]), (1.0, 1.0, 1));
        assert_eq!([67, 71, 75, 79].map(float), [0.0, 0.0, 1024.0, 512.0]);
        assert_eq!((number(83), number(87)), (1, 13), "four sides of three points, and the first");
        assert_eq!(data.len(), 91 + 13 * 8 + 1 + 16);
        assert_eq!(data[91 + 13 * 8], 1, "it is closed");
    }

    #[test]
    fn what_the_game_cannot_draw_is_refused() {
        let line = r#"<path fill="none" stroke="red" d="M0 0 H9"/>"#;
        let shades = r#"<defs><linearGradient id="a"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs><rect width="9" height="9" fill="url(#a)"/>"#;
        for inside in ["", line, shades] {
            assert!(from_svg(square(inside).as_bytes()).is_err(), "{inside}");
        }
        assert!(from_svg(b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='2'><rect width='1' height='1'/></svg>").is_err());
        assert!(from_svg(b"no drawing").is_err());
    }
}
