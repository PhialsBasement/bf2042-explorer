//! Finding the startup files' key, with a small initfs made for the test.
use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use bf2042_explorer::{archive::SIGNATURE_SIZE, initfs};

const KEY: initfs::Key = *b"tungtungtungsahu";

/// One file, "a.cfg", sealed the way the game does it.
fn sealed_listing() -> Vec<u8> {
    // a list holding one map, whose "$file" is a map of name and payload
    let mut listing = b"\x81\x1f\x82\x1d\x02$file\0\x15\x07name\0\x06a.cfg\0\x13payload\0\x02hi".to_vec();
    listing[1] = (listing.len() - 2) as u8;
    listing.resize(48, 0);
    let sealed = cbc::Encryptor::<aes::Aes128>::new(&KEY.into(), &KEY.into()).encrypt_padded_vec_mut::<Pkcs7>(&listing);
    let mut out = vec![0; SIGNATURE_SIZE];
    out.extend([0x82, sealed.len() as u8 + 12, 0x13]);
    out.extend(b"encrypted\0");
    out.push(sealed.len() as u8);
    out.extend(sealed);
    out
}

#[test]
fn the_key_is_found_wherever_it_sits_in_a_program() {
    let initfs = sealed_listing();
    let mut program: Vec<u8> = (0..100_000u32).map(|i| (i * 7919 >> 5) as u8).collect();
    assert_eq!(initfs::find_key(&program, &initfs).unwrap(), None);
    for place in [0, 51_204, program.len() - KEY.len()] {
        let old = program[place..place + KEY.len()].to_vec();
        program[place..place + KEY.len()].copy_from_slice(&KEY);
        assert_eq!(initfs::find_key(&program, &initfs).unwrap(), Some(KEY), "at {place}");
        program[place..place + KEY.len()].copy_from_slice(&old);
    }
}

#[test]
fn a_saved_key_loads_again_and_a_damaged_one_does_not() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("new/initfs.key");
    assert_eq!(initfs::load_key(&path), None);
    initfs::save_key(&path, &KEY).unwrap();
    assert_eq!(initfs::load_key(&path), Some(KEY));
    std::fs::write(&path, "not a key").unwrap();
    assert_eq!(initfs::load_key(&path), None);
}
