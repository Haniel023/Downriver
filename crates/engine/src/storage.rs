//! The partial file and the checkpoint beside it.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;

/// Bytes `start..end`, of which `start..pos` are on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    pub pos: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Checkpoint {
    pub url: String,
    pub total: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub segments: Vec<Segment>,
}

impl Checkpoint {
    /// True if the segments cover the file exactly once. Guards against a damaged checkpoint.
    pub fn is_sound(&self) -> bool {
        let mut next = 0;
        self.segments.iter().all(|s| {
            let ok = s.start == next && s.pos >= s.start && s.pos <= s.end;
            next = s.end;
            ok
        }) && next == self.total
    }
}

pub fn part_path(dest: &Path) -> PathBuf {
    with_suffix(dest, ".downriver")
}

pub fn checkpoint_path(dest: &Path) -> PathBuf {
    with_suffix(dest, ".downriver.json")
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    s.into()
}

/// Opens and locks the partial file, so two downloads can never write to it together.
pub fn open_part(dest: &Path) -> Result<File, Error> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)?;
    }
    open_locked(&part_path(dest))
}

pub fn open_locked(path: &Path) -> Result<File, Error> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Busy),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

pub fn load(dest: &Path) -> Option<Checkpoint> {
    serde_json::from_slice(&std::fs::read(checkpoint_path(dest)).ok()?).ok()
}

/// Flushes the data, then replaces the checkpoint. The order matters: a checkpoint must
/// never claim bytes that a power cut could still lose.
pub fn save(file: &File, dest: &Path, checkpoint: &Checkpoint) -> io::Result<()> {
    file.sync_data()?;
    write_json(&checkpoint_path(dest), checkpoint)
}

pub fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let tmp = with_suffix(path, ".tmp");
    let mut out = File::create(&tmp)?;
    out.write_all(&serde_json::to_vec(value)?)?;
    out.sync_all()?;
    drop(out);
    std::fs::rename(tmp, path)
}

pub fn remove_checkpoint(dest: &Path) -> io::Result<()> {
    match std::fs::remove_file(checkpoint_path(dest)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Empties the file and gives it its full length.
pub fn reset(file: &File, total: u64) -> io::Result<()> {
    file.set_len(0)?;
    set_sparse(file);
    file.set_len(total)
}

/// Without this, NTFS writes zeros over everything before the first write near the end of
/// the file, which stalls large segmented downloads. Unsupported file systems just skip it.
#[cfg(windows)]
fn set_sparse(file: &File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE};
    let mut returned = 0u32;
    // SAFETY: the handle is open for the whole call and the control code takes no buffers.
    unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(windows))]
fn set_sparse(_: &File) {}

#[cfg(windows)]
pub fn write_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_write(buf, offset)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

/// Fills `buf` with what the file has from `offset` on.
#[cfg(windows)]
pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut done = 0;
    while done < buf.len() {
        match file.seek_read(&mut buf[done..], offset + done as u64)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => done += n,
        }
    }
    Ok(())
}

#[cfg(unix)]
pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(unix)]
pub fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
}

pub fn sha256(mut file: &File) -> io::Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        match file.read(&mut buf)? {
            0 => break,
            n => hash.update(&buf[..n]),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Moves the finished file into place, as "name (1).ext" and so on if the name is taken.
pub fn finish(file: File, dest: &Path) -> io::Result<PathBuf> {
    file.sync_all()?;
    drop(file);
    let target = place(&part_path(dest), dest)?;
    remove_checkpoint(dest)?;
    Ok(target)
}

/// Gives a complete file its final name, or the next free one.
pub fn place(from: &Path, dest: &Path) -> io::Result<PathBuf> {
    mark_as_downloaded(from);
    let target = reserve(dest)?;
    if let Err(e) = std::fs::rename(from, &target) {
        let _ = std::fs::remove_file(&target); // our own empty placeholder
        return Err(e);
    }
    Ok(target)
}

/// Tags the file as coming from the internet, as browsers do, so that Windows checks
/// programs before running them. File systems without this feature just skip it.
#[cfg(windows)]
fn mark_as_downloaded(file: &Path) {
    let stream = with_suffix(file, ":Zone.Identifier");
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(not(windows))]
fn mark_as_downloaded(_: &Path) {}

/// Deletes an unfinished download.
pub fn discard_partial(dest: &Path) -> io::Result<()> {
    remove_checkpoint(dest)?;
    let part = part_path(dest);
    // Videos made of pieces keep them in a folder.
    if part.is_dir() {
        return std::fs::remove_dir_all(part);
    }
    match std::fs::remove_file(part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Bytes already saved for an unfinished download.
pub fn saved_bytes(dest: &Path) -> Option<u64> {
    if let Some(bytes) = crate::stream::saved_bytes(&part_path(dest)) {
        return Some(bytes);
    }
    let saved = load(dest).filter(|c| c.is_sound())?;
    Some(saved.segments.iter().map(|s| s.pos - s.start).sum())
}

/// Claims a free name by creating an empty file, so nothing can take it before the rename.
fn reserve(dest: &Path) -> io::Result<PathBuf> {
    let stem = dest.file_stem().unwrap_or_default().to_string_lossy();
    let ext = dest
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut candidate = dest.to_path_buf();
    let mut n = 0;
    loop {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            // Windows reports an existing folder as "access denied".
            Err(_) if candidate.exists() => {
                n += 1;
                candidate = dest.with_file_name(format!("{stem} ({n}){ext}"));
            }
            Err(e) => return Err(e),
        }
    }
}
