use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub struct Entry<'a> {
    pub name: &'a OsStr,
    pub dir: bool,
    pub dev: u64,
    pub ino: u64,
    pub links: u64,
    pub size: u64,
}

pub fn list(path: &Path, mut each: impl FnMut(Entry)) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    match bulk::list(path, &mut each) {
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => {}
        done => return done,
    }
    one_by_one(path, &mut each)
}

fn one_by_one(path: &Path, each: &mut impl FnMut(Entry)) -> io::Result<()> {
    for entry in fs::read_dir(path)?.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        each(Entry {
            name: &entry.file_name(),
            dir: meta.is_dir(),
            dev: meta.dev(),
            ino: meta.ino(),
            links: meta.nlink(),
            size: meta.blocks() * 512,
        });
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod bulk {
    use super::Entry;
    use libc::*;
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::fs;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::Path;

    const ATTR_CMN_ERROR: attrgroup_t = 0x2000_0000;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;

    thread_local! {
        static BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0; 128 << 10]);
    }

    struct Reader<'a>(&'a [u8]);

    impl Reader<'_> {
        fn u32(&mut self) -> u32 {
            let (n, rest) = self.0.split_first_chunk().expect("short record");
            self.0 = rest;
            u32::from_ne_bytes(*n)
        }

        fn u64(&mut self) -> u64 {
            let (n, rest) = self.0.split_first_chunk().expect("short record");
            self.0 = rest;
            u64::from_ne_bytes(*n)
        }
    }

    pub fn list(path: &Path, each: &mut impl FnMut(Entry)) -> io::Result<()> {
        let dir = fs::OpenOptions::new().read(true).custom_flags(O_DIRECTORY | O_NOFOLLOW).open(path)?;
        let mut want = attrlist {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: ATTR_CMN_RETURNED_ATTRS
                | ATTR_CMN_ERROR
                | ATTR_CMN_NAME
                | ATTR_CMN_DEVID
                | ATTR_CMN_OBJTYPE
                | ATTR_CMN_FILEID,
            volattr: 0,
            dirattr: ATTR_DIR_MOUNTSTATUS,
            fileattr: ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE,
            forkattr: 0,
        };
        BUFFER.with_borrow_mut(|buffer| {
            loop {
                let count = unsafe {
                    getattrlistbulk(
                        dir.as_raw_fd(),
                        (&raw mut want).cast(),
                        buffer.as_mut_ptr().cast(),
                        buffer.len(),
                        FSOPT_NOFOLLOW as u64,
                    )
                };
                if count < 0 {
                    return Err(io::Error::last_os_error());
                }
                if count == 0 {
                    return Ok(());
                }
                let mut rest = &buffer[..];
                for _ in 0..count {
                    let (record, next) = rest.split_at(Reader(rest).u32() as usize);
                    rest = next;
                    if let Some(entry) = parse(record, path) {
                        each(entry);
                    }
                }
            }
        })
    }

    fn parse<'a>(record: &'a [u8], folder: &Path) -> Option<Entry<'a>> {
        let mut r = Reader(&record[4..]);
        let [common, _, dir, file, _] = std::array::from_fn(|_| r.u32());
        if common & ATTR_CMN_ERROR != 0 && r.u32() != 0 {
            return None;
        }
        let start = record.len() - r.0.len() + r.u32() as usize;
        let len = r.u32() as usize;
        let name = OsStr::from_bytes(&record[start..start + len - 1]);
        let dev = r.u32() as i32;
        let kind = r.u32();
        let ino = r.u64();
        if kind == VLNK {
            return None;
        }
        let mut entry = Entry { name, dir: kind == VDIR, dev: dev as u64, ino, links: 1, size: 0 };
        if dir & ATTR_DIR_MOUNTSTATUS != 0 && r.u32() & DIR_MNTSTATUS_MNTPOINT != 0 {
            entry.dev = folder.join(name).symlink_metadata().ok()?.dev();
        }
        if file & ATTR_FILE_LINKCOUNT != 0 {
            entry.links = r.u32().into();
        }
        if file & ATTR_FILE_ALLOCSIZE != 0 {
            entry.size = r.u64();
        }
        Some(entry)
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn bulk_matches_stat() {
        for path in ["/", "/usr/bin", "/System/Volumes", "/Applications", "/private/var", "/dev", "/bin"] {
            let (mut fast, mut slow) = (BTreeMap::new(), BTreeMap::new());
            let row = |e: Entry| (e.name.to_owned(), (e.dir, e.dev, if e.dir { (0, 0, 0) } else { (e.ino, e.links, e.size) }));
            bulk::list(path.as_ref(), &mut |e| _ = fast.extend([row(e)])).unwrap();
            one_by_one(path.as_ref(), &mut |e| _ = slow.extend([row(e)])).unwrap();
            assert_eq!(fast, slow, "{path}");
        }
    }
}
