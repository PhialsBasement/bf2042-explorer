//! Damaged or hostile files must give an error, never a crash.
use bf2042_explorer::{archive, ebx::Ebx, initfs, mesh::Mesh, sound, tagged, texture::Texture};

/// Long enough to pass every header check and reach the offsets inside.
const SIZE: usize = 4096;

fn patterns() -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = [0x00, 0x01, 0x7f, 0xff].map(|byte| vec![byte; SIZE]).to_vec();
    out.push(Vec::new());
    // a simple generator, so that a failure can be repeated
    let mut state = 2042u32;
    for size in [1, 7, 144, 600, SIZE] {
        out.push(
            (0..size)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect(),
        );
    }
    out
}

#[test]
fn no_reader_crashes_on_nonsense() {
    for data in patterns() {
        let _ = tagged::parse(&data);
        let _ = archive::inflate(&data);
        let _ = archive::Toc::parse(data.clone());
        let _ = archive::Bundle::parse(&data, &[]);
        let _ = Ebx::parse(&data);
        let _ = Texture::parse(&data);
        let _ = Mesh::parse(&data);
        let _ = initfs::parse(&data, &[0; 16]);
        let _ = initfs::find_key(&data, &data);
        let _ = sound::split(&data);
    }
}

#[test]
fn a_block_that_claims_more_than_it_holds_is_an_error() {
    let claimed_size = 100u16;
    let mut block = vec![0, 0, 0, 100, 0, 0x70];
    block.extend(claimed_size.to_be_bytes());
    block.extend([0; 10]);
    assert!(archive::inflate(&block).is_err());
}

#[test]
fn a_stored_block_comes_back_unchanged() {
    let body = b"tung tung";
    let mut block = vec![0, 0, 0, body.len() as u8, 0, 0x70, 0, body.len() as u8];
    block.extend(body);
    assert_eq!(archive::inflate(&block).unwrap(), body);
}
