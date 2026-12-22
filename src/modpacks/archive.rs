//! Reads a few files out of a zip on a site's file host without downloading the whole thing, which can be hundreds of
//! megabytes: a zip's list of files is at its end, and hosts send any part of a file.

use std::io::Read;

use flate2::read::DeflateDecoder;
use laravel::http::client;
use laravel::prelude::*;

/// Where the end of the list is looked for: the most its last record can take.
const TAIL: u64 = 22 + 65_535;
const MAX_LIST: u64 = 32 * 1024 * 1024;
/// The most one file may take, unpacked.
const MAX_FILE: u64 = 16 * 1024 * 1024;

pub struct Archive {
    url: String,
    size: u64,
    entries: Vec<Entry>,
}

struct Entry {
    name: String,
    compression: u16,
    compressed: u64,
    offset: u64,
}

impl Archive {
    /// Reads the list of what's in the zip at `url`, which is `size` bytes long.
    pub async fn open(url: &str, size: u64) -> laravel::Result<Self> {
        let start = size.saturating_sub(TAIL);
        let tail = range(url, start, size).await?;
        let end = tail
            .windows(4)
            .rposition(|bytes| bytes == b"PK\x05\x06")
            .filter(|at| at + 22 <= tail.len())
            .ok_or_else(broken)?;
        let (length, offset) = (u64::from(u32_at(&tail, end + 12)?), u64::from(u32_at(&tail, end + 16)?));
        if offset + length > size || length > MAX_LIST {
            return Err(broken());
        }
        let list = if offset >= start {
            let from = usize::try_from(offset - start)?;
            tail[from..from + usize::try_from(length)?].to_vec()
        } else {
            range(url, offset, offset + length).await?
        };

        Ok(Self {
            url: url.to_owned(),
            size,
            entries: entries(&list)?,
        })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// The file's contents. `None` when it isn't in there.
    pub async fn read(&self, name: &str) -> laravel::Result<Option<Vec<u8>>> {
        let Some(entry) = self.entries.iter().find(|entry| entry.name == name) else {
            return Ok(None);
        };
        if entry.compressed > MAX_FILE {
            return Err(broken());
        }
        // Its own header is before it, with a name and extras of up to 64 KiB each.
        let end = (entry.offset + 30 + 2 * 65_535 + entry.compressed).min(self.size);
        let bytes = range(&self.url, entry.offset, end).await?;
        if !bytes.starts_with(b"PK\x03\x04") {
            return Err(broken());
        }
        let from = 30 + usize::from(u16_at(&bytes, 26)?) + usize::from(u16_at(&bytes, 28)?);
        let data = bytes
            .get(from..from + usize::try_from(entry.compressed)?)
            .ok_or_else(broken)?;

        let mut contents = Vec::new();
        match entry.compression {
            0 => contents.extend_from_slice(data),
            8 => {
                DeflateDecoder::new(data)
                    .take(MAX_FILE + 1)
                    .read_to_end(&mut contents)
                    .map_err(|_| broken())?;
            }
            _ => return Err(broken()),
        }
        if contents.len() as u64 > MAX_FILE {
            return Err(broken());
        }

        Ok(Some(contents))
    }
}

fn entries(list: &[u8]) -> laravel::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut at = 0;
    while list.get(at..at + 4) == Some(b"PK\x01\x02".as_slice()) {
        let name = usize::from(u16_at(list, at + 28)?);
        let extra = usize::from(u16_at(list, at + 30)?) + usize::from(u16_at(list, at + 32)?);
        let bytes = list.get(at + 46..at + 46 + name).ok_or_else(broken)?;
        entries.push(Entry {
            // Some tools on Windows write backslashes.
            name: String::from_utf8_lossy(bytes).replace('\\', "/"),
            compression: u16_at(list, at + 10)?,
            compressed: u64::from(u32_at(list, at + 20)?),
            offset: u64::from(u32_at(list, at + 42)?),
        });
        at += 46 + name + extra;
    }

    Ok(entries)
}

/// The bytes from `start` up to `end`.
async fn range(url: &str, start: u64, end: u64) -> laravel::Result<Vec<u8>> {
    let response = client::get(url)
        .header("range", format!("bytes={start}-{}", end.saturating_sub(1)))
        .header("user-agent", crate::addons::USER_AGENT)
        .timeout(20.seconds())
        .await
        .map_err(|error| {
            tracing::warn!(url, %error, "couldn't read part of a modpack");
            laravel::abort_with(
                502,
                "Couldn't download the modpack's list of mods. Try again in a moment.",
            )
        })?;
    // A host that ignores the range would send everything with a 200.
    if response.status().as_u16() != 206 || response.bytes().len() as u64 != end - start {
        tracing::warn!(url, status = %response.status(), "a host didn't send the part of a modpack asked for");
        return Err(laravel::abort_with(
            502,
            "Couldn't download the modpack's list of mods. Try again in a moment.",
        ));
    }

    Ok(response.bytes().to_vec())
}

fn u16_at(bytes: &[u8], at: usize) -> laravel::Result<u16> {
    let bytes = bytes.get(at..at + 2).ok_or_else(broken)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> laravel::Result<u32> {
    let bytes = bytes.get(at..at + 4).ok_or_else(broken)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn broken() -> laravel::Error {
    super::unreadable("its archive is damaged or in a format the panel doesn't know")
}
