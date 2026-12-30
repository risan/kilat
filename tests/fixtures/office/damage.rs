//! Damages a file in many ways, always the same ones.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Calls `open` with damaged copies of a fixture. It passes when nothing panics.
pub fn try_damaged(fixture: &Path, rounds: usize, open: impl Fn(&Path)) {
    let original = std::fs::read(fixture).unwrap();
    let copy = copy_path(fixture);
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };

    for round in 0..rounds {
        let mut bytes = original.clone();
        if round % 4 == 0 {
            bytes.truncate(random(original.len()));
        } else {
            for _ in 0..1 + random(8) {
                let at = random(bytes.len());
                bytes[at] = if random(2) == 0 { random(256) as u8 } else { 0xFF };
            }
        }

        std::fs::write(&copy, bytes).unwrap();
        open(&copy);
    }

    let _ = std::fs::remove_file(copy);
}

fn copy_path(fixture: &Path) -> PathBuf {
    let name = fixture.file_name().unwrap().to_str().unwrap();
    // The tests of one process run at the same time.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("kilat-damaged-{}-{number}-{name}", std::process::id()))
}

/// Writes a zip without compression, so that damage reaches the XML itself.
pub fn store_uncompressed(fixture: &Path) -> PathBuf {
    copy_zip(fixture, "stored", |_, _| {})
}

/// A copy of a zip with another text in one part.
#[allow(dead_code, reason = "each test file has its own copy of this module")]
pub fn with_part(fixture: &Path, part: &str, write: impl Fn(&mut String)) -> PathBuf {
    copy_zip(fixture, "changed", |name, bytes| {
        if name == part {
            let mut text = String::new();
            write(&mut text);
            *bytes = text.into_bytes();
        }
    })
}

/// A zip in which one part has another content than its checksum says.
#[allow(dead_code, reason = "each test file has its own copy of this module")]
pub fn with_wrong_checksum(fixture: &Path, from: &str, to: &str) -> PathBuf {
    assert_eq!(from.len(), to.len());
    let path = store_uncompressed(fixture);
    let mut bytes = std::fs::read(&path).unwrap();
    let found = bytes.windows(from.len()).position(|part| part == from.as_bytes());
    let at = found.expect("the text is in the file");
    bytes[at..at + to.len()].copy_from_slice(to.as_bytes());
    std::fs::write(&path, bytes).unwrap();

    path
}

fn copy_zip(fixture: &Path, extension: &str, change: impl Fn(&str, &mut Vec<u8>)) -> PathBuf {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(fixture).unwrap()).unwrap();
    let path = copy_path(&fixture.with_extension(extension));
    let mut out = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        let name = file.name().unwrap().into_owned();
        change(&name, &mut bytes);
        out.start_file(name, options).unwrap();
        out.write_all(&bytes).unwrap();
    }

    out.finish().unwrap();
    path
}
