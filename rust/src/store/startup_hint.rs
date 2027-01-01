use super::*;

const MARKER: &str = ".startup-hint-shown";

impl Store {
    /// Claim the one-time suggestion without writing either document or its seed.
    pub fn claim_startup_hint(&self, workspace: &Self) -> bool {
        if self.document != PREFERENCES || workspace.document != DOCUMENT || self.root != workspace.root
            || self.expected.is_some() || self.seed_dir.is_some()
            || workspace.expected.is_some() || workspace.seed_dir.is_some()
        {
            return false;
        }
        match fs::create_dir(&self.root) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => return false,
            _ => {}
        }
        let Ok(_directory) = open_directory(&self.root) else { return false; };
        // Recheck the destinations in case another process has saved since we opened them.
        let absent = |name| matches!(fs::symlink_metadata(self.root.join(name)),
            Err(error) if error.kind() == ErrorKind::NotFound);
        if !absent(PREFERENCES) || !absent(DOCUMENT) { return false; }
        // Existence is the signal. Never overwrite an existing file or follow a link.
        OpenOptions::new().write(true).create_new(true)
            .share_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.root.join(MARKER)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_parent() -> tempfile::TempDir {
        tempfile::tempdir_in(env::current_exe().unwrap().parent().unwrap()).unwrap()
    }

    fn stores(root: &Path) -> (Store, Store) {
        let prefs = Store::preferences_in(root.into()).unwrap().0;
        let workspace = Store::open_in(root.into()).unwrap().0;
        (prefs, workspace)
    }

    #[test]
    fn startup_hint_claim_only_creates_its_own_marker_once() {
        let parent = temporary_parent();
        let root = parent.path().join("private-profile");
        let (prefs, workspace) = stores(&root);
        assert!(!root.exists());
        assert!(prefs.claim_startup_hint(&workspace));
        let (prefs, workspace) = stores(&root);
        assert!(!prefs.claim_startup_hint(&workspace));
        let mut files = fs::read_dir(&root).unwrap();
        assert_eq!(files.next().unwrap().unwrap().file_name(), MARKER);
        assert!(files.next().is_none());
        drop(files);
        parent.close().unwrap();
    }

    #[test]
    fn parallel_startup_hint_claims_cannot_both_succeed() {
        let parent = temporary_parent();
        let root = parent.path().join("private-profile");
        let start = std::sync::Barrier::new(2);
        let outcome = std::thread::scope(|scope| {
            [stores(&root), stores(&root)].map(|(prefs, workspace)| {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    prefs.claim_startup_hint(&workspace)
                })
            }).map(|job| job.join().unwrap())
        });
        assert_ne!(outcome[0], outcome[1]);
        assert!(fs::read(root.join(MARKER)).unwrap().is_empty());
        parent.close().unwrap();
    }

    #[test]
    fn startup_hint_skips_existing_or_intervening_preferences_and_workspaces() {
        let parent = temporary_parent();
        for doc in [PREFERENCES, DOCUMENT] {
            let root = parent.path().join(doc);
            fs::create_dir(&root).unwrap();
            let (prefs, workspace) = stores(&root);
            fs::write(root.join(doc), b"existing or corrupt").unwrap();
            assert!(!prefs.claim_startup_hint(&workspace));
            let (prefs, workspace) = stores(&root);
            assert!(!prefs.claim_startup_hint(&workspace));
            assert!(!root.join(MARKER).exists());
            assert_eq!(fs::read(root.join(doc)).unwrap(), b"existing or corrupt");
            assert!(!root.join(LOCK).exists());
        }
        parent.close().unwrap();
    }

    #[test]
    fn startup_hint_skips_seeded_and_inaccessible_destinations() {
        let parent = temporary_parent();
        let root = parent.path().join("private-profile");
        let seed = parent.path().join("seed-profile");
        let (mut prefs, mut workspace) = stores(&root);
        prefs.seed_dir = Some(seed.clone());
        assert!(!prefs.claim_startup_hint(&workspace));
        prefs.seed_dir = None;
        workspace.seed_dir = Some(seed);
        assert!(!prefs.claim_startup_hint(&workspace));
        assert!(!root.exists());
        workspace.seed_dir = None;
        // A file substituted for the destination must never be truncated or followed.
        fs::write(&root, b"not a profile directory").unwrap();
        assert!(!prefs.claim_startup_hint(&workspace));
        assert_eq!(fs::read(&root).unwrap(), b"not a profile directory");
        parent.close().unwrap();
    }
}
