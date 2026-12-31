// SPDX-License-Identifier: GPL-2.0-only
//! File boundary for the editor and LWM preferences.
//!
//! The on-disk size, identity and format are separate from the normalized
//! rope. Never publish a partial load or mark an edit saved before commit.
//! Small JSON files use a bounded byte buffer. Documents stream directly
//! into Ropey so peak memory does not include full raw and decoded copies.
//! On save, size the encoded output from the rope's LF count before opening
//! a temporary file. The editor and Ropey must agree on LF-only line breaks.
use crate::document::{Document, Ending, Format, MAX_BYTES, Result};
use ropey::{Rope, RopeBuilder};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Stamp(u64, u64, u64, i64, i64, i64, i64);
impl From<&Metadata> for Stamp {
    fn from(m: &Metadata) -> Self {
        Self(
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    }
}
#[derive(Clone, Debug)]
pub struct Target {
    pub path: PathBuf,
    pub stamp: Option<Stamp>,
}
pub struct Loaded {
    pub target: Target,
    pub format: Format,
    pub text: Rope,
    pub mixed: bool,
}

/// O_NONBLOCK prevents waiting on a FIFO before the regular-file check.
fn open_snapshot(path: &Path, limit: usize) -> Result<(fs::File, Stamp)> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| e.to_string())?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("Only regular files can be opened.".into());
    }
    if m.len() > limit as u64 {
        return Err(format!("File exceeds the {limit}-byte limit."));
    }
    Ok((f, Stamp::from(&m)))
}

fn verify(f: &fs::File, stamp: &Stamp) -> Result<()> {
    // Some virtual files advertise a zero length yet return data. Reject
    // these and concurrent growth instead of presenting a truncated file.
    let mut reader = f;
    if reader.read(&mut [0u8; 1]).map_err(|e| e.to_string())? != 0
        || *stamp != Stamp::from(&f.metadata().map_err(|e| e.to_string())?)
    {
        return Err("File changed during reading. Please retry.".into());
    }
    Ok(())
}

pub fn read_bounded(path: &Path, limit: usize) -> Result<(Vec<u8>, Stamp)> {
    let (mut f, stamp) = open_snapshot(path, limit)?;
    let mut bytes = vec![0; stamp.2 as usize];
    f.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    verify(&f, &stamp)?;
    Ok((bytes, stamp))
}

/// Each block ends at a scalar boundary. A trailing CR is carried to the
/// next block to distinguish a lone CR from a split CRLF. Each flag records
/// presence only, because a mixed file needs confirmation regardless of ratio.
const BLOCK: usize = 64 * 1024;
const LF: u8 = 1;
const CR: u8 = 2;
const CRLF: u8 = 4;

/// CR and CRLF already give us every line boundary in a block with no
/// standalone LF. Retain the longest byte run as a conservative bound
/// on scalar width, plus the offset of the unfinished line.
struct Compacted {
    len: usize,
    longest: usize,
    tail: usize,
}

/// Return the normalized prefix length. The caller retains the allocation.
/// Scan runs between CRs instead of copying each byte of a Windows file.
/// The write cursor never passes unread bytes, even with adjacent CRs.
fn compact_endings(bytes: &mut [u8], endings: &mut u8) -> Compacted {
    let mut longest = 0;
    let mut read = 0;
    let mut write = 0;
    loop {
        // A CRLF-only file used to scan each run twice looking for a
        // standalone LF. Search for either marker until we have seen one.
        let tail = &bytes[read..];
        let next = if *endings & LF == 0 {
            match memchr::memchr2(b'\r', b'\n', tail) {
                Some(i) if tail[i] == b'\n' => {
                    *endings |= LF;
                    memchr::memchr(b'\r', &tail[i + 1..]).map(|n| n + i + 1)
                }
                other => other,
            }
        } else {
            memchr::memchr(b'\r', tail)
        };
        let cr = next.map_or(bytes.len(), |i| read + i);
        if read != write {
            bytes.copy_within(read..cr, write);
        }
        longest = longest.max(cr - read);
        if cr == bytes.len() {
            return Compacted {
                len: write + cr - read,
                longest,
                tail: write,
            };
        }
        write += cr - read;
        read = cr + 1;
        if bytes.get(read) == Some(&b'\n') {
            *endings |= CRLF;
            read += 1;
        } else {
            *endings |= CR;
        }
        bytes[write] = b'\n';
        write += 1;
    }
}

/// Clipboard strings are already owned. Reuse the buffer for normalization
/// instead of keeping both intermediate and final replacements alive.
pub fn compact_paste(bytes: &mut [u8]) -> Result<&str> {
    // The clipboard already has a default format. Only its text matters.
    let mut ignored = LF;
    let len = compact_endings(bytes, &mut ignored).len;
    let block = &bytes[..len];
    if memchr::memchr(0, block).is_some() {
        return Err("Pasted text contains a NUL character.".into());
    }
    simdutf8::basic::from_utf8(block).map_err(|_| "Invalid UTF-8 after paste normalization.".into())
}

fn decode(mut input: impl Read, mut remaining: usize) -> Result<(Rope, Format, bool)> {
    let mut buffer = vec![0u8; BLOCK.min(remaining)];
    let mut rope = RopeBuilder::new();
    let mut width = 0;
    let mut endings = 0;
    let mut carry = 0;
    let mut bom = false;
    let mut first = true;
    while remaining > 0 {
        let n = remaining.min(buffer.len() - carry);
        input
            .read_exact(&mut buffer[carry..carry + n])
            .map_err(|e| e.to_string())?;
        remaining -= n;
        let size = carry + n;
        let mut end = size;
        if remaining != 0 {
            // At most the last scalar can be partial. Defer checking those
            // bytes to the next from_utf8 call, including malformed prefixes.
            let mut start = size - 1;
            while start > size - 4 && buffer[start] & 0xc0 == 0x80 {
                start -= 1
            }
            if buffer[start] >= 0x80 || buffer[start] == b'\r' {
                end = start;
            }
        }
        let mut bytes = &mut buffer[..end];
        if first {
            first = false;
            bom = bytes.starts_with(b"\xef\xbb\xbf");
            if bom {
                bytes = &mut bytes[3..];
            }
        }
        if memchr::memchr(0, bytes).is_some() {
            return Err("Binary data or NUL characters cannot be edited.".into());
        }
        let block = compact_endings(bytes, &mut endings);
        bytes = &mut bytes[..block.len];
        let s = simdutf8::basic::from_utf8(bytes).map_err(|_| "This file is not valid UTF-8.")?;
        width = if endings & LF == 0 && width + block.longest <= crate::document::MAX_LINE {
            // No line can exceed the limit. The previous width only
            // contributes when no line ended in this block.
            let prefix = if block.tail == 0 { width } else { 0 };
            prefix + s[block.tail..].chars().count()
        } else {
            crate::document::check_lines(s, width)?
        };
        rope.append(s);
        carry = size - end;
        buffer.copy_within(end..size, 0);
    }
    let ending = match endings {
        CR => Ending::Cr,
        CRLF => Ending::CrLf,
        _ => Ending::Lf,
    };
    Ok((
        rope.finish(),
        Format { ending, bom },
        endings.count_ones() > 1,
    ))
}
pub fn load(path: &Path) -> Result<Loaded> {
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    let (file, stamp) = open_snapshot(&path, MAX_BYTES)?;
    let (text, format, mixed) = decode(&file, stamp.2 as usize)?;
    verify(&file, &stamp)?;
    Ok(Loaded {
        target: Target {
            path,
            stamp: Some(stamp),
        },
        text,
        format,
        mixed,
    })
}
fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(Some(m)),
        Ok(_) => Err("Cannot overwrite a link, folder or special file.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
pub fn destination(path: &Path) -> Result<Target> {
    let name = path.file_name().ok_or("Choose a filename.")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let path = parent.canonicalize().map_err(|e| e.to_string())?.join(name);
    Ok(Target {
        stamp: metadata(&path)?.as_ref().map(Stamp::from),
        path,
    })
}
/// Every LF adds one extra byte for CRLF, including a final LF. Ropey
/// counts the empty line after that LF, so subtract one even at EOF.
fn encoded_len(text: &Rope, format: Format) -> usize {
    let extra = (text.len_lines() - 1) * (format.ending.string().len() - 1);
    text.len_bytes() + extra + if format.bom { '\u{feff}'.len_utf8() } else { 0 }
}

pub fn save(doc: &Document, target: &Target) -> Result<Target> {
    let text = &doc.now.text;
    let size = encoded_len(text, doc.format);
    if size > MAX_BYTES {
        return Err("Encoded output exceeds 16 MiB. Choose LF or reduce the text.".into());
    }
    atomic_write(target, |file| {
        let mut writer = BufWriter::with_capacity(BLOCK.min(size), file);
        if doc.format.bom {
            writer
                .write_all("\u{feff}".as_bytes())
                .map_err(|e| e.to_string())?;
        }
        let mut converted = String::new();
        for part in text.chunks() {
            let bytes = if doc.format.ending == Ending::Lf {
                part.as_bytes()
            } else {
                converted.clear();
                let mut start = 0;
                for i in memchr::memchr_iter(b'\n', part.as_bytes()) {
                    converted.push_str(&part[start..i]);
                    converted.push_str(doc.format.ending.string());
                    start = i + 1;
                }
                converted.push_str(&part[start..]);
                converted.as_bytes()
            };
            writer.write_all(bytes).map_err(|e| e.to_string())?;
        }
        writer.flush().map_err(|e| e.to_string())
    })
}

/// Text files and PDF exports share the same overwrite and race checks.
/// Recheck immediately before the rename. New paths use no-clobber persist.
pub fn atomic_write(
    target: &Target,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<Target> {
    let path = &target.path;
    let dir = path.parent().ok_or("Missing destination folder.")?;
    let current = metadata(path)?;
    if current.as_ref().map(Stamp::from) != target.stamp {
        return Err("The file changed on disk. Reload it or save a copy.".into());
    }
    let mut tmp = NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    if let Some(old) = &current {
        if old.nlink() != 1
            || old.uid() != tmp.as_file().metadata().map_err(|e| e.to_string())?.uid()
        {
            return Err("This file is hard-linked or owned by another user. Save a copy.".into());
        }
    }
    write(tmp.as_file_mut())?;
    if let Some(old) = current {
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(old.mode() & 0o777))
            .map_err(|e| e.to_string())?;
    }
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    if metadata(path)?.as_ref().map(Stamp::from) != target.stamp {
        return Err("The file changed while saving. Save a copy.".into());
    }
    let saved = if target.stamp.is_some() {
        tmp.persist(path)
    } else {
        tmp.persist_noclobber(path)
    }
    .map_err(|e| e.to_string())?;
    let stamp = Stamp::from(&saved.metadata().map_err(|e| e.to_string())?);
    if let Ok(folder) = fs::File::open(dir) {
        let _ = folder.sync_all();
    }
    Ok(Target {
        path: path.clone(),
        stamp: Some(stamp),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_scalars_and_truncated_prefixes() {
        let mut bytes = Vec::new();
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        for i in 0..16 {
            assert!(simdutf8::basic::from_utf8(&bytes[i..]).is_ok());
            for n in 1..4 {
                assert!(simdutf8::basic::from_utf8(&bytes[i..bytes.len() - n]).is_err());
            }
        }
    }

    #[test]
    fn utf8_grammar_at_vector_boundaries() {
        // Exercise both ends of each byte class. Compare checked
        // decoding with the standard library across vector boundaries.
        let alphabet = [
            0, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1, 0xec,
            0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xff,
        ];
        let mut buf = [b'x'; 128];
        for start in 12..=16 {
            for mut key in 0..alphabet.len().pow(4) {
                for b in &mut buf[start..start + 4] {
                    *b = alphabet[key % alphabet.len()];
                    key /= alphabet.len();
                }
                let s = buf.as_slice();
                assert_eq!(
                    simdutf8::basic::from_utf8(s).ok(),
                    std::str::from_utf8(s).ok(),
                    "{s:x?}"
                );
            }
            buf.fill(b'x');
        }
    }

    #[test]
    fn predicted_size_matches_encoded_bytes() {
        for input in ["", "\n", "a\n\n", "Ä\u{2028}\u{2029}\u{85}\n🌲"] {
            let text = Rope::from_str(input);
            for ending in [Ending::Lf, Ending::Cr, Ending::CrLf] {
                for bom in [false, true] {
                    let prefix = if bom { "\u{feff}" } else { "" };
                    let encoded = prefix.to_owned() + &input.replace('\n', ending.string());
                    assert_eq!(encoded_len(&text, Format { ending, bom }), encoded.len());
                }
            }
        }
    }

    #[test]
    fn oversized_crlf_output_keeps_the_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft");
        fs::write(&path, "original").unwrap();
        let target = destination(&path).unwrap();
        let mut d = Document::new(&"\n".repeat(MAX_BYTES / 2), Format::default(), 0);
        d.format.ending = Ending::CrLf;
        assert_eq!(encoded_len(&d.now.text, d.format), MAX_BYTES);
        d.format.bom = true;
        assert!(save(&d, &target).unwrap_err().contains("16 MiB"));
        assert_eq!(fs::read_to_string(path).unwrap(), "original");
    }
}
