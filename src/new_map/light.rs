//! A scan of a whole sky, made into the two pictures that the game's skies have.
use std::f32::consts::TAU;
use std::path::Path;

use glam::{Vec2, Vec3};
use image::{DynamicImage, ImageReader, Rgb, Rgb32FImage};

use crate::{Error, Result};

/// The game's skies are as wide as this or half of it.
const WIDEST: u32 = 8192;
const NARROWEST: u32 = 1024;
const AROUND_SIZE: (u32, u32) = (256, 128);
/// The second picture is a blur: first made this small.
const BLUR_WIDTH: u32 = 32;
/// The sun is looked for in squares of this many pixels.
const STEP: u32 = 16;
/// How bright the game's sky of the map that the other values are from is, on
/// average.
const BRIGHTNESS: f32 = 0.123;
/// The game draws the sun itself. What is more times as bright as the middle of
/// the sky is its disc in the scan.
const SUN: f32 = 20.0;

/// The sky from the horizon up, and a blur of all around with the ground. Both
/// have the sun in the middle, as the game turns them to where its sun is.
pub fn pictures(path: &Path) -> Result<(Rgb32FImage, Rgb32FImage)> {
    let bad = |e: image::ImageError| Error::new(format!("{}: {e}", path.display()));
    let mut reader = ImageReader::open(path)?;
    // the largest scans are 8192 by 4096, which the usual limit is too low for
    reader.no_limits();
    let (width, height) = ImageReader::open(path)?.into_dimensions().map_err(bad)?;
    if !(NARROWEST..=WIDEST).contains(&width) || !width.is_power_of_two() || width != 2 * height {
        return Err(Error::new(format!("{}: a sky is twice as wide as high, {NARROWEST} to {WIDEST}, and not {width} by {height}", path.display())));
    }
    let DynamicImage::ImageRgb32F(scan) = reader.decode().map_err(bad)? else {
        return Err(Error::new(format!("{} has no light in it, only colours", path.display())));
    };
    Ok(from_scan(&scan))
}

fn from_scan(scan: &Rgb32FImage) -> (Rgb32FImage, Rgb32FImage) {
    let (width, height) = scan.dimensions();
    let small = smaller(scan, STEP);
    let sun = sun_column(&small) * STEP + STEP / 2;

    let mut levels: Vec<f32> = small.pixels().map(luminance).collect();
    levels.sort_by(f32::total_cmp);
    let limit = levels[levels.len() / 2] * SUN;
    let without_sun = |pixel: &Rgb<f32>| {
        let level = luminance(pixel);
        if level > limit { pixel.0.map(|value| value * limit / level) } else { pixel.0.map(|value| value.max(0.0)) }
    };
    let upper = small.rows().take(small.height() as usize / 2).flatten();
    let average = upper.map(|pixel| luminance(&Rgb(without_sun(pixel)))).sum::<f32>() / (small.width() * small.height() / 2) as f32;
    let scale = BRIGHTNESS / average.max(f32::MIN_POSITIVE);

    let turned = |x: u32, y: u32| Rgb(without_sun(scan.get_pixel((x + sun + width / 2) % width, y)).map(|value| value * scale));
    let panorama = Rgb32FImage::from_fn(width, height / 2, turned);
    // the ground is as light as the air above it, as in the game's own
    let horizon = panorama.rows().rev().take(STEP as usize).flatten().map(|pixel| Vec3::from(pixel.0)).sum::<Vec3>() / (width * STEP) as f32;
    let all = Rgb32FImage::from_fn(width, height, |x, y| if y < height / 2 { turned(x, y) } else { Rgb(horizon.to_array()) });
    let blur = smaller(&all, width / BLUR_WIDTH);
    (panorama, Rgb32FImage::from_fn(AROUND_SIZE.0, AROUND_SIZE.1, |x, y| between(&blur, x, y)))
}

/// Squares of pixels made into one. The image library cannot do this, as it
/// takes light for colours, which end at white.
fn smaller(image: &Rgb32FImage, step: u32) -> Rgb32FImage {
    Rgb32FImage::from_fn(image.width() / step, image.height() / step, |x, y| {
        let square = (0..step * step).map(|i| Vec3::from(image.get_pixel(x * step + i % step, y * step + i / step).0));
        Rgb((square.sum::<Vec3>() / (step * step) as f32).to_array())
    })
}

/// A pixel of the second picture, softly from those of a smaller one. The
/// picture goes on from its right edge to its left.
fn between(small: &Rgb32FImage, x: u32, y: u32) -> Rgb<f32> {
    let (width, height) = (small.width(), small.height());
    let across = (x as f32 + 0.5) / AROUND_SIZE.0 as f32 * width as f32 - 0.5 + width as f32;
    let down = ((y as f32 + 0.5) / AROUND_SIZE.1 as f32 * height as f32 - 0.5).clamp(0.0, (height - 1) as f32);
    let pixel = |x: u32, y: u32| Vec3::from(small.get_pixel(x % width, y.min(height - 1)).0);
    let (left, top) = (across as u32, down as u32);
    let row = |y: u32| pixel(left, y).lerp(pixel(left + 1, y), across.fract());
    Rgb(row(top).lerp(row(top + 1), down.fract()).to_array())
}

/// The middle of the brightest patch. It can lie across the picture's edge, so
/// this adds directions and not columns.
fn sun_column(sky: &Rgb32FImage) -> u32 {
    let brightest = sky.pixels().map(luminance).fold(0.0, f32::max);
    let angle = |x: u32| x as f32 / sky.width() as f32 * TAU;
    let patch = sky.enumerate_pixels().filter(|(_, _, pixel)| luminance(pixel) >= brightest / 2.0);
    let direction = patch.map(|(x, _, _)| Vec2::from_angle(angle(x))).sum::<Vec2>();
    (direction.to_angle().rem_euclid(TAU) / TAU * sky.width() as f32).round() as u32 % sky.width()
}

fn luminance(pixel: &Rgb<f32>) -> f32 {
    let [red, green, blue] = pixel.0;
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_is_in_the_middle_and_the_sky_as_bright_as_the_games() {
        // blue above, dark below, and a sun left of the middle
        let (sun_x, sun_y) = (300, 120);
        let scan = Rgb32FImage::from_fn(1024, 512, |x, y| {
            let is_sun = x.abs_diff(sun_x) < 20 && y.abs_diff(sun_y) < 20;
            Rgb(if is_sun { [9000.0; 3] } else if y < 256 { [0.3, 0.6, 1.2] } else { [0.1; 3] })
        });
        let (panorama, around) = from_scan(&scan);
        assert_eq!((panorama.dimensions(), around.dimensions()), ((1024, 256), AROUND_SIZE));
        let sun = panorama.enumerate_pixels().filter(|(_, _, pixel)| pixel.0[0] > pixel.0[2] * 0.9);
        let (count, across) = sun.fold((0, 0), |(count, across), (x, _, _)| (count + 1, across + x));
        assert!((across / count).abs_diff(512) < 16, "the sun is at {} of 1024", across / count);
        let average = panorama.pixels().map(luminance).sum::<f32>() / (1024.0 * 256.0);
        assert!((average - BRIGHTNESS).abs() < 0.01, "{average}");
    }
}
