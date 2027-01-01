//! A small BC6H encoder, for pictures of light such as skies: one pair of
//! colours and sixteen steps per block.
use half::f16;
use image::Rgb32FImage;
use rayon::prelude::*;

use crate::bc7::STEPS;

/// The form with one pair of colours, of ten bits for each channel.
const FORM: u128 = 3;
const FORM_BITS: u32 = 5;
const COLOUR_BITS: u32 = 10;
/// Light is kept as the bits of a small float, which go up with its logarithm.
const BRIGHTEST: f32 = 31743.0;

pub fn encode(image: &Rgb32FImage) -> Vec<u8> {
    let (wide, high) = (image.width().div_ceil(4), image.height().div_ceil(4));
    let tile = |left: u32, top: u32| -> [glam::Vec3; 16] {
        std::array::from_fn(|i| {
            let (x, y) = (left + i as u32 % 4, top + i as u32 / 4);
            let light = image.get_pixel(x.min(image.width() - 1), y.min(image.height() - 1)).0;
            glam::Vec3::from(light.map(|value| (f16::from_f32(value.max(0.0)).to_bits() as f32).min(BRIGHTEST)))
        })
    };
    (0..high).into_par_iter().flat_map_iter(|y| (0..wide).flat_map(move |x| block(&tile(x * 4, y * 4)))).collect()
}

fn block(pixels: &[glam::Vec3; 16]) -> [u8; 16] {
    let middle = pixels.iter().sum::<glam::Vec3>() / 16.0;
    let far = |from: glam::Vec3| pixels.iter().copied().max_by(|a, b| a.distance_squared(from).total_cmp(&b.distance_squared(from))).unwrap_or(middle);
    let first = far(middle);
    let mut ends = [first, far(first)].map(|end| end.to_array().map(short));
    let mut steps = pixels.map(|pixel| nearest(pixel, &ends));
    // the form drops the first step's top bit, so it must be zero
    if steps[0] > 7 {
        ends.swap(0, 1);
        steps = steps.map(|step| 15 - step);
    }
    let mut out = FORM;
    let mut at = FORM_BITS;
    let mut put = |value: u32, size: u32| {
        out |= (value as u128) << at;
        at += size;
    };
    ends.iter().flatten().for_each(|&value| put(value, COLOUR_BITS));
    for (i, step) in steps.into_iter().enumerate() {
        put(step, if i == 0 { 3 } else { 4 });
    }
    out.to_le_bytes()
}

/// A channel in ten bits, and back to what the reader has of it in between.
fn short(value: f32) -> u32 {
    ((value / 31.0) as u32).min((1 << COLOUR_BITS) - 1)
}

fn long(value: u32) -> u32 {
    match value {
        0 => 0,
        1023 => 0xffff,
        _ => ((value << 16) + 0x8000) >> COLOUR_BITS,
    }
}

fn nearest(pixel: glam::Vec3, ends: &[[u32; 3]; 2]) -> u32 {
    let error = |step: u32| {
        let share = STEPS[step as usize];
        let mixed: [f32; 3] = std::array::from_fn(|k| (((64 - share) * long(ends[0][k]) + share * long(ends[1][k]) + 32) >> 6) as f32 * 31.0 / 64.0);
        glam::Vec3::from(mixed).distance_squared(pixel)
    };
    (0..16).min_by(|&a, &b| error(a).total_cmp(&error(b))).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_reads_back_close_to_what_it_was() {
        // softly from a darker to a brighter part, as in a sky; some is brighter than white
        let light = |x: u32, y: u32| [0.2, 0.3, 0.5].map(|dark| dark + (x + y) as f32 * 0.02);
        let image = Rgb32FImage::from_fn(64, 32, |x, y| image::Rgb(light(x, y)));
        for (i, block) in encode(&image).chunks_exact(16).enumerate() {
            let mut read = [0.0f32; 48];
            bcdec_rs::bc6h_float(block, &mut read, 12, false);
            for (k, pixel) in read.chunks_exact(3).enumerate() {
                let wanted = light(i as u32 % 16 * 4 + k as u32 % 4, i as u32 / 16 * 4 + k as u32 / 4);
                for (read, wanted) in pixel.iter().zip(wanted) {
                    assert!((read - wanted).abs() < 0.06 * wanted, "{read} for {wanted}");
                }
            }
        }
    }
}
