use std::{
    env, fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

pub fn folder() -> Option<PathBuf> {
    Some(env::home_dir()?.join("Library/Application Support/phone-control"))
}

pub fn create_private(folder: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)
}
