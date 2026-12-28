//! A postcard is an ordinary, non-animated 640×400 RGB PNG. The only
//! metadata we write is one uncompressed UTF-8 iTXt field. The first line
//! is its title, the rest is a single editable Faux manuscript.
//! Image bytes and source are separated *before* either reaches the game.
//! The game must ask to open the buffered source, then ask to rehearse it.
use super::{MAX_BYTES, clean, fits};
use crate::thumbnail;
use base64::prelude::*;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub(super) const MAX_FILE: usize = 1_150_000;
const HEAD: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\x80\0\0\x01\x90\x08\x02\0\0\0";
const LABEL: &[u8] = b"StarHarbor.Faux.1\0\0\0\0\0"; // keyword, no compression, language + translated keyword empty
const FIRST: usize = 33;

fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}
fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub(super) struct Card {
    pub title: String,
    pub front: String,
    pub source: String,
}

fn metadata(title: &str, source: &str) -> io::Result<()> {
    if title.trim().is_empty()
        || title.chars().count() > 44
        || title.contains(['\r', '\n'])
        || title != clean(title)
        || source.len() > MAX_BYTES
        || source.trim().is_empty()
        || !fits(source)
        || clean(source) != source
    {
        return Err(bad());
    }
    // A common accident when pasting a key into a letter or a comment.
    if [title, source].into_iter().any(|s| {
        s.split("sk-").skip(1).any(|tail| {
            tail.bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
                .count()
                >= 16
        })
    }) {
        return Err(bad());
    }
    Ok(())
}

/// Only this title's own file profile is imported. Reject other text, compressed
/// metadata, ancillary payloads, duplicate fields, trailing bytes and huge sizes.
fn inspect(raw: &[u8], tagged: bool) -> io::Result<Option<(usize, &str)>> {
    if raw.len() > MAX_FILE || !raw.starts_with(HEAD) {
        return Err(bad());
    }
    let mut offset = 8;
    let mut data = false;
    let mut record = None;
    while offset < raw.len() {
        let start = offset;
        let left = &raw[start..];
        if left.len() < 12 {
            return Err(bad());
        }
        let n = u32::from_be_bytes(left[..4].try_into().unwrap()) as usize;
        if n > left.len() - 12 {
            return Err(bad());
        }
        let crc = u32::from_be_bytes(left[8 + n..12 + n].try_into().unwrap());
        if checksum(&left[4..8 + n]) != crc {
            return Err(bad());
        }
        let body = &left[8..8 + n];
        offset += 12 + n;
        match &left[4..8] {
            b"IHDR" if start == 8 && n == 13 => {}
            b"iTXt" if tagged && start == FIRST && n <= MAX_BYTES + 256 => {
                let text = body.strip_prefix(LABEL).ok_or_else(bad)?;
                let s = std::str::from_utf8(text).map_err(|_| bad())?;
                record = Some((offset, s));
            }
            b"IDAT" => data = true,
            b"IEND" if data && n == 0 && offset == raw.len() && record.is_some() == tagged => {
                return Ok(record);
            }
            _ => return Err(bad()),
        }
    }
    Err(bad())
}

pub(super) fn tagged(raw: &[u8]) -> bool {
    const KEY: &[u8] = b"StarHarbor.Faux.";
    raw.windows(KEY.len()).any(|s| s == KEY)
}

pub(super) fn recognized(path: &Path) -> bool {
    let mut header = [0u8; FIRST + 8 + LABEL.len()];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok()
        && header.starts_with(HEAD)
        && &header[FIRST + 4..FIRST + 8] == b"iTXt"
        && header.ends_with(LABEL)
}

pub(super) fn encode(packet: &str) -> io::Result<Vec<u8>> {
    if packet.len() > 1_550_000 {
        return Err(bad());
    }
    let (title, rest) = packet.split_once('\n').ok_or_else(bad)?;
    let (photo, source) = rest.split_once('\n').ok_or_else(bad)?;
    metadata(title, source)?;
    let bytes = BASE64_STANDARD
        .decode(photo.strip_prefix(thumbnail::PREFIX).ok_or_else(bad)?)
        .map_err(|_| bad())?;
    inspect(&bytes, false)?;
    thumbnail::decode(photo).map_err(|_| bad())?;
    let n = LABEL.len() + title.len() + 1 + source.len();
    let mut output = Vec::with_capacity(bytes.len() + n + 12);
    output.extend_from_slice(&bytes[..FIRST]);
    output.extend_from_slice(&(n as u32).to_be_bytes());
    output.extend_from_slice(b"iTXt");
    output.extend_from_slice(LABEL);
    output.extend_from_slice(title.as_bytes());
    output.push(b'\n');
    output.extend_from_slice(source.as_bytes());
    let crc = checksum(&output[FIRST + 4..]);
    output.extend_from_slice(&crc.to_be_bytes());
    output.extend_from_slice(&bytes[FIRST..]);
    if output.len() > MAX_FILE {
        return Err(bad());
    }
    Ok(output)
}

pub(super) fn decode(raw: &[u8]) -> io::Result<Card> {
    let (end, text) = inspect(raw, true)?.ok_or_else(bad)?;
    let (title, source) = text.split_once('\n').ok_or_else(bad)?;
    metadata(title, source)?;
    let picture = [&raw[..FIRST], &raw[end..]].concat();
    let front = thumbnail::PREFIX.to_string() + &BASE64_STANDARD.encode(picture);
    thumbnail::decode(&front).map_err(|_| bad())?;
    Ok(Card {
        title: title.to_owned(),
        source: source.to_owned(),
        front,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn face() -> String {
        thumbnail::encode(&[86, 146, 170, 255], 1, 1, (640, 400)).unwrap()
    }
    fn saved() -> Vec<u8> {
        encode(&format!(
            "鲸鱼邮局\n{}\n// 送你一封信\nfn build(){{}}\n",
            face()
        ))
        .unwrap()
    }
    #[test]
    fn readable_in_regular_viewer_and_strips_script_from_preview() {
        let bytes = saved();
        let rgb = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(rgb.dimensions(), (640, 400));
        assert_eq!(&rgb.get_pixel(204, 100).0, &[86, 146, 170]);
        let card = decode(&bytes).unwrap();
        assert_eq!(card.title, "鲸鱼邮局");
        assert_eq!(card.front, face());
        assert_eq!(card.source, "// 送你一封信\nfn build(){}\n");
    }
    #[test]
    fn strict_limits_and_single_complete_record() {
        let bytes = saved();
        let (end, _) = inspect(&bytes, true).unwrap().unwrap();
        assert!(decode(&[&bytes[..end], &bytes[FIRST..]].concat()).is_err());
        assert!(decode(&[bytes.as_slice(), b"x"].concat()).is_err());
        for &i in &[
            0,
            12,
            21,
            30,
            34,
            41,
            56,
            end - 1,
            end + 26,
            bytes.len() - 1,
        ] {
            let mut edited = bytes.clone();
            edited[i] ^= 0x80;
            assert!(decode(&edited).is_err());
            assert!(decode(&bytes[..i]).is_err());
        }
        let photo = face();
        let pure = BASE64_STANDARD
            .decode(&photo[thumbnail::PREFIX.len()..])
            .unwrap();
        assert!(decode(&pure).is_err());
        for code in [
            " ".to_string(),
            "a".repeat(MAX_BYTES + 1),
            "\n".repeat(1024),
            "a\0b".to_string(),
            format!("// {}{}", "sk-", "x".repeat(32)),
        ] {
            assert!(encode(&format!("图\n{photo}\n{code}")).is_err());
        }
        assert!(encode("标题\nfile:///home/elsewhere\nfn build(){}").is_err());
        assert!(
            encode(&format!(
                "标题\n{}\nfn build(){{}}",
                thumbnail::encode(&[1; 4], 1, 1, (320, 200)).unwrap()
            ))
            .is_err()
        );
    }
}
