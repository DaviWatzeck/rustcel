use ironcalc::base::types::Workbook;
use std::{
    collections::HashMap,
    env, fs,
    io::{Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

const SLOT_COUNT: usize = 8;
const MAX_PAYLOAD: u64 = 256 * 1024 * 1024;
// Bump the format suffix when the workbook or import metadata representation changes.
const VERSION: &[u8] = concat!("rustcel-xlsx/", env!("CARGO_PKG_VERSION"), "/1").as_bytes();

pub(super) type ImportedWorkbook = (Workbook, HashMap<String, String>, bool);

pub(super) struct OpenCache {
    path: PathBuf,
    source: blake3::Hash,
}

impl OpenCache {
    pub(super) fn for_snapshot(snapshot: &[u8]) -> Option<Self> {
        let directory = if let Some(path) = env::var_os("RUSTCEL_XLSX_CACHE") {
            if path.is_empty() || path == "off" {
                return None;
            }
            PathBuf::from(path)
        } else if cfg!(windows) {
            PathBuf::from(env::var_os("LOCALAPPDATA")?)
                .join("RUSTCEL")
                .join("Cache")
        } else {
            env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?
                .join("RUSTCEL")
        };
        Some(Self::new(directory, snapshot))
    }

    fn new(directory: PathBuf, snapshot: &[u8]) -> Self {
        let source = blake3::hash(snapshot);
        let slot = usize::from(source.as_bytes()[0]) % SLOT_COUNT;
        Self {
            path: directory.join(format!("xlsx-{slot}.bin")),
            source,
        }
    }

    pub(super) fn load(&self) -> Option<ImportedWorkbook> {
        let mut file = fs::File::open(&self.path).ok()?;
        let header_length = VERSION.len() + 64;
        let payload_length = file
            .metadata()
            .ok()?
            .len()
            .checked_sub(header_length as u64)?;
        if payload_length > MAX_PAYLOAD {
            return None;
        }
        let mut header = vec![0; header_length];
        file.read_exact(&mut header).ok()?;
        let (version, fingerprints) = header.split_at(VERSION.len());
        let (source, payload_hash) = fingerprints.split_at(32);
        if version != VERSION || source != self.source.as_bytes() {
            return None;
        }
        let mut payload = Vec::with_capacity(payload_length as usize);
        file.take(payload_length + 1)
            .read_to_end(&mut payload)
            .ok()?;
        if payload.len() as u64 != payload_length
            || blake3::hash(&payload).as_bytes() != payload_hash
        {
            return None;
        }
        bitcode::decode(&payload).ok()
    }

    pub(super) fn store_in_background(
        self,
        workbook: &Workbook,
        sheet_metadata: &HashMap<String, String>,
        formula_cache_complete: bool,
    ) {
        let Some(permit) = WritePermit::acquire() else {
            return;
        };
        // Sheet data shares row chunks until either copy changes. The cache
        // writer owns this snapshot, so edits cannot leak into future opens.
        let imported = (
            workbook.clone(),
            sheet_metadata.clone(),
            formula_cache_complete,
        );
        let _ = thread::Builder::new()
            .name("rustcel-xlsx-cache".into())
            .spawn(move || {
                let _permit = permit;
                #[cfg(windows)]
                {
                    use windows_sys::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
                    };
                    // The write should yield to the first render and edits.
                    unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN as i32);
                    }
                }
                let _ = self.store(&imported);
            });
    }

    fn store(&self, imported: &ImportedWorkbook) -> std::io::Result<()> {
        let directory = self.path.parent().expect("cache directory");
        fs::create_dir_all(directory)?;
        let payload = bitcode::encode(imported);
        if payload.len() as u64 > MAX_PAYLOAD {
            return Ok(());
        }
        let mut output = tempfile::NamedTempFile::new_in(directory)?;
        output.write_all(VERSION)?;
        output.write_all(self.source.as_bytes())?;
        output.write_all(blake3::hash(&payload).as_bytes())?;
        output.write_all(&payload)?;
        output.persist(&self.path)?;
        Ok(())
    }
}

static WRITING_CACHE: AtomicBool = AtomicBool::new(false);

struct WritePermit;

impl WritePermit {
    fn acquire() -> Option<Self> {
        WRITING_CACHE
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for WritePermit {
    fn drop(&mut self) {
        WRITING_CACHE.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironcalc::base::Model;

    #[test]
    fn reopening_uses_only_the_matching_complete_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let cache = OpenCache::new(directory.path().into(), b"original xlsx");
        let mut model = Model::new_empty("Planilha", "en", "UTC", "en").unwrap();
        model.set_user_input(0, 1, 1, "10".into()).unwrap();
        model.set_user_input(0, 1, 2, "=A1*2".into()).unwrap();
        model.evaluate();
        let snapshot = model.workbook.clone();
        model.set_user_input(0, 1, 1, "99".into()).unwrap();
        model.evaluate();

        let metadata = HashMap::from([(
            "xl/worksheets/sheet1.xml".into(),
            "<worksheet><autoFilter ref=\"A1:B2\"/></worksheet>".into(),
        )]);
        cache
            .store(&(snapshot.clone(), metadata.clone(), true))
            .unwrap();
        let (reopened, metadata_reopened, complete) = cache.load().unwrap();
        assert_eq!(reopened, snapshot);
        assert_ne!(reopened, model.workbook);
        assert_eq!(metadata_reopened, metadata);
        assert!(complete);

        let changed = OpenCache {
            path: cache.path.clone(),
            source: blake3::hash(b"modified externally"),
        };
        assert!(changed.load().is_none());

        let mut bytes = fs::read(&cache.path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&cache.path, &bytes).unwrap();
        assert!(cache.load().is_none());
        fs::write(&cache.path, VERSION).unwrap();
        assert!(cache.load().is_none());
    }
}
