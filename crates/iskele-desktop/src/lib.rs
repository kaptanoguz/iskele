//! Freedesktop `.desktop` catalog, window matching, icons, Jump Lists, Trash, and Folder Stacks.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`).

pub mod icons;
pub mod matcher;
pub mod recent;
pub mod scanner;
pub mod stacks;
pub mod trash;

use iskele_core::{DesktopApp, DesktopRepository, RecentFile, Result, WindowInfo};

/// Placeholder Freedesktop desktop repository.
#[derive(Debug, Default)]
pub struct LocalDesktopRepository {
    apps: Vec<DesktopApp>,
}

impl DesktopRepository for LocalDesktopRepository {
    fn refresh(&mut self) -> Result<()> {
        Ok(())
    }

    fn apps(&self) -> &[DesktopApp] {
        &self.apps
    }

    fn find_by_id(&self, desktop_id: &str) -> Option<&DesktopApp> {
        self.apps.iter().find(|app| app.desktop_id == desktop_id)
    }

    fn match_window(&self, _window: &WindowInfo) -> Option<&DesktopApp> {
        None
    }

    fn recent_files_for(&self, _app: &DesktopApp, _limit: usize) -> Vec<RecentFile> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_repository_refresh_succeeds() {
        let mut repo = LocalDesktopRepository::default();
        repo.refresh().expect("refresh");
        assert!(repo.apps().is_empty());
    }
}
