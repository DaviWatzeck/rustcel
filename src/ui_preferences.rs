use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(super) const DEFAULT_QUICK_ACTIONS: [bool; 5] = [false, false, true, true, true];
const RECENT_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub quick_actions: [bool; 5],
    pub quick_actions_below: bool,
    pub ribbon_collapsed: bool,
    pub status_metrics: [bool; 6],
    pub formula_bar_visible: bool,
    pub formula_expanded: bool,
    pub formula_height: f32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            quick_actions: DEFAULT_QUICK_ACTIONS,
            quick_actions_below: false,
            ribbon_collapsed: false,
            status_metrics: super::selection_summary::DEFAULT_METRICS,
            formula_bar_visible: true,
            formula_expanded: false,
            formula_height: super::FORMULA_BAR_DEFAULT_HEIGHT,
        }
    }
}

pub(super) fn profile_path() -> Option<PathBuf> {
    if let Some(path) = env::var_os("RUSTCEL_UI_PREFERENCES").filter(|path| !path.is_empty()) {
        return Some(path.into());
    }
    let root = if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    }?;
    Some(root.join("RUSTCEL").join("preferencias.json"))
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Profile {
    #[serde(flatten)]
    preferences: Preferences,
    recent_files: Vec<PathBuf>,
}

pub(super) enum RecentAction {
    Remember(PathBuf),
    Remove(PathBuf),
    Clear,
}

impl RecentAction {
    pub(super) fn apply(&self, files: &mut Vec<PathBuf>) {
        match self {
            Self::Remember(path) => {
                files.retain(|file| file != path);
                files.insert(0, path.clone());
                files.truncate(RECENT_LIMIT);
            }
            Self::Remove(path) => files.retain(|file| file != path),
            Self::Clear => files.clear(),
        }
    }
}

fn read(path: &Path) -> io::Result<Profile> {
    match fs::read(path) {
        Ok(data) => {
            let mut profile: Profile = serde_json::from_slice(&data).unwrap_or_default();
            profile.recent_files.retain(|file| file.is_absolute());
            profile.recent_files.truncate(RECENT_LIMIT);
            Ok(profile)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Profile::default()),
        Err(error) => Err(error),
    }
}

pub(super) struct Store {
    path: PathBuf,
    observed: Preferences,
    committed: Preferences,
}

impl Store {
    pub(super) fn open(path: PathBuf) -> (Self, Preferences, Vec<PathBuf>) {
        let loaded = read(&path).unwrap_or_default();
        (
            Self {
                path,
                observed: loaded.preferences,
                committed: loaded.preferences,
            },
            loaded.preferences,
            loaded.recent_files,
        )
    }

    pub(super) fn update(&mut self, next: Preferences) -> io::Result<()> {
        if next == self.observed {
            return Ok(());
        }
        self.observed = next;
        if next == self.committed {
            return Ok(());
        }

        let previous = self.committed;
        let changed =
            |old: bool, new: bool, from_disk: bool| if old == new { from_disk } else { new };
        self.edit(|profile| {
            let saved = profile.preferences;
            profile.preferences = Preferences {
                quick_actions: std::array::from_fn(|i| {
                    changed(
                        previous.quick_actions[i],
                        next.quick_actions[i],
                        saved.quick_actions[i],
                    )
                }),
                quick_actions_below: changed(
                    previous.quick_actions_below,
                    next.quick_actions_below,
                    saved.quick_actions_below,
                ),
                ribbon_collapsed: changed(
                    previous.ribbon_collapsed,
                    next.ribbon_collapsed,
                    saved.ribbon_collapsed,
                ),
                status_metrics: std::array::from_fn(|i| {
                    changed(
                        previous.status_metrics[i],
                        next.status_metrics[i],
                        saved.status_metrics[i],
                    )
                }),
                formula_bar_visible: changed(
                    previous.formula_bar_visible,
                    next.formula_bar_visible,
                    saved.formula_bar_visible,
                ),
                formula_expanded: changed(
                    previous.formula_expanded,
                    next.formula_expanded,
                    saved.formula_expanded,
                ),
                formula_height: if previous.formula_height == next.formula_height {
                    saved.formula_height
                } else {
                    next.formula_height
                },
            };
            true
        })?;
        self.committed = next;
        Ok(())
    }

    pub(super) fn update_recent(&self, action: &RecentAction) -> io::Result<Vec<PathBuf>> {
        let profile = self.edit(|profile| {
            let previous = profile.recent_files.clone();
            action.apply(&mut profile.recent_files);
            previous != profile.recent_files
        })?;
        Ok(profile.recent_files)
    }

    fn edit(&self, apply: impl FnOnce(&mut Profile) -> bool) -> io::Result<Profile> {
        let folder = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        // Merge under a separate lock so it remains held during atomic replacement.
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("lock"))?;
        lock.lock()?;

        let mut profile = read(&self.path)?;
        if apply(&mut profile) {
            let mut temp = tempfile::NamedTempFile::new_in(folder)?;
            serde_json::to_writer_pretty(&mut temp, &profile)?;
            temp.write_all(b"\n")?;
            temp.as_file().sync_all()?;
            temp.persist(&self.path)?;
        }
        Ok(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_survives_reopening_and_combines_changes_from_two_windows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perfil/preferencias.json");
        let (mut first, mut layout, _) = Store::open(path.clone());
        let (mut second, mut appearance, _) = Store::open(path.clone());
        first.update(layout).unwrap();
        assert!(!path.exists());
        layout.quick_actions[0] = true;
        layout.quick_actions_below = true;
        layout.ribbon_collapsed = true;
        first.update(layout).unwrap();
        appearance.quick_actions[1] = true;
        appearance.formula_bar_visible = false;
        appearance.formula_expanded = true;
        appearance.formula_height = 90.;
        appearance.status_metrics[3] = true;
        second.update(appearance).unwrap();
        let (_, restored, _) = Store::open(path);
        assert!(restored.quick_actions[0] && restored.quick_actions[1]);
        assert!(restored.quick_actions_below && restored.ribbon_collapsed);
        assert!(!restored.formula_bar_visible && restored.formula_expanded);
        assert_eq!(restored.formula_height, 90.);
        assert!(restored.status_metrics[3]);
    }

    #[test]
    fn recent_workbooks_merge_across_windows_without_touching_workbook_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferencias.json");
        fs::write(&path, r#"{"ribbon_collapsed":true}"#).unwrap();
        let first_file = dir.path().join("primeira.xlsx");
        let second_file = dir.path().join("segunda.xlsx");
        fs::write(&first_file, b"conteudo da pasta").unwrap();
        let (first, _, _) = Store::open(path.clone());
        let (mut second, mut preferences, initial) = Store::open(path.clone());
        assert!(preferences.ribbon_collapsed);
        assert!(initial.is_empty());

        first
            .update_recent(&RecentAction::Remember(first_file.clone()))
            .unwrap();
        let files = second
            .update_recent(&RecentAction::Remember(second_file.clone()))
            .unwrap();
        assert_eq!(files, [second_file.clone(), first_file.clone()]);
        let files = first
            .update_recent(&RecentAction::Remember(first_file.clone()))
            .unwrap();
        assert_eq!(files, [first_file.clone(), second_file.clone()]);
        preferences.formula_bar_visible = false;
        second.update(preferences).unwrap();
        assert_eq!(Store::open(path.clone()).2, files);
        assert_eq!(
            second
                .update_recent(&RecentAction::Remove(first_file.clone()))
                .unwrap(),
            [second_file]
        );
        assert!(
            first
                .update_recent(&RecentAction::Clear)
                .unwrap()
                .is_empty()
        );
        let (_, restored, recents) = Store::open(path);
        assert!(!restored.formula_bar_visible && restored.ribbon_collapsed);
        assert!(recents.is_empty());
        assert_eq!(fs::read(first_file).unwrap(), b"conteudo da pasta");

        let mut files = Vec::new();
        for index in 0..=RECENT_LIMIT {
            RecentAction::Remember(dir.path().join(format!("{index}.xlsx"))).apply(&mut files);
        }
        assert_eq!(files.len(), RECENT_LIMIT);
        assert_eq!(files.last(), Some(&dir.path().join("1.xlsx")));
    }
}
