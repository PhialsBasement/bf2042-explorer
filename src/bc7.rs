//! A small BC7 encoder: mode 6, two colours and sixteen steps per block.
use image::RgbaImage;
use rayon::prelude::*;

pub(crate) const STEPS: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

pub type Pixels = [[u8; 4]; 16];

pub fn encode(image: &RgbaImage) -> Vec<u8> {
    let (wide, high) = (image.width().div_ceil(4), image.height().div_ceil(4));
    (0..high)
        .into_par_iter()
        .flat_map_iter(|y| (0..wide).flat_map(move |x| block(&tile(image, x * 4, y * 4))))
        .collect()
}

/// Small mips are narrower than a block, so their edge repeats.
fn tile(image: &RgbaImage, left: u32, top: u32) -> Pixels {
    std::array::from_fn(|i| {
        let (x, y) = (left + i as u32 % 4, top + i as u32 / 4);
        image.get_pixel(x.min(image.width() - 1), y.min(image.height() - 1)).0
    })
}

pub fn block(pixels: &Pixels) -> [u8; 16] {
    let mut ends = ends(pixels);
    let mut steps = pixels.map(|p| nearest(p, &ends));
    // the format drops the first step's top bit, so it must be zero
    if steps[0] > 7 {
        ends.swap(0, 1);
        steps = steps.map(|s| 15 - s);
    }
    let mut out = 1u128 << 6;
    let mut at = 7;
    let mut put = |value: u32, size: u32| {
        out |= (value as u128) << at;
        at += size;
    };
    for channel in 0..4 {
        ends.iter().for_each(|end| put(end[channel] as u32 >> 1, 7));
    }
    ends.iter().for_each(|end| put(end[0] as u32 & 1, 1));
    for (i, step) in steps.into_iter().enumerate() {
        put(step, if i == 0 { 3 } else { 4 });
    }
    out.to_le_bytes()
}

/// The two pixels furthest apart along the direction colours spread in.
fn ends(pixels: &Pixels) -> [[u8; 4]; 2] {
    let point = |p: [u8; 4]| glam::Vec4::from(p.map(f32::from));
    let middle = pixels.iter().map(|&p| point(p)).sum::<glam::Vec4>() / 16.0;
    let far = |from: glam::Vec4| {
        let by = |a: &&[u8; 4], b: &&[u8; 4]| point(**a).distance_squared(from).total_cmp(&point(**b).distance_squared(from));
        *pixels.iter().max_by(by).unwrap_or(&pixels[0])
    };
    let first = far(middle);
    [first, far(point(first))].map(shared_low_bit)
}

/// All four channels of an end share their lowest bit.
fn shared_low_bit(colour: [u8; 4]) -> [u8; 4] {
    let odd = colour.iter().filter(|&&c| c & 1 == 1).count() >= 2;
    colour.map(|c| c & !1 | odd as u8)
}

fn nearest(pixel: [u8; 4], ends: &[[u8; 4]; 2]) -> u32 {
    let error = |step: u32| {
        let share = STEPS[step as usize];
        (0..4)
            .map(|k| {
                let mixed = ((64 - share) * ends[0][k] as u32 + share * ends[1][k] as u32 + 32) >> 6;
                mixed.abs_diff(pixel[k] as u32).pow(2)
            })
            .sum::<u32>()
    };
    (0..16).min_by_key(|&step| error(step)).unwrap_or(0)
}
