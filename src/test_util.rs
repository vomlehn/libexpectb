//! What the tests of libexpectb, the expectb command and the ping test
//! programs share. It is built only for libexpectb's own tests and for a
//! crate that asks for the `test-util` feature, as a dev-dependency.

use std::path::{Path, PathBuf};

/// A directory of a test's own, under the system's temporary directory,
/// removed when it is dropped, so that a test that fails leaves nothing
/// behind. It is used as the path it is.
pub struct TestDir {
    /// The directory
    pub path: PathBuf,
}

impl TestDir {
    /// Make a test's directory, empty: one left by an earlier run of the
    /// same test is removed first.
    ///
    /// # Arguments
    ///
    /// * `name` - What to call it; the process's id is added, so that
    ///            tests run at once by different processes don't share one
    ///
    /// # Returns
    ///
    /// The directory.
    ///
    /// # Panics
    ///
    /// If it can't be made.
    pub fn new(name: impl AsRef<str>) -> TestDir {
        let path = std::env::temp_dir().join(format!(
            "{}-{}",
            name.as_ref(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TestDir { path }
    }

    /// Give the path of a file in the directory, as text, as an I/O
    /// object's arguments take it.
    ///
    /// # Arguments
    ///
    /// * `name` - The file's name
    ///
    /// # Returns
    ///
    /// The path.
    pub fn file(&self, name: &str) -> String {
        self.path.join(name).to_string_lossy().into_owned()
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;

    /// Give the directory's path.
    ///
    /// # Returns
    ///
    /// The path.
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    /// Remove the directory and what is in it.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
