//! Stage complete files alongside their destinations so replacements stay on
//! the same filesystem, including when the two outputs live on different mounts.
use anyhow::{bail, ensure, Context, Result};
use same_file::Handle;
use std::{
    fs::{self, File, Permissions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile};

use crate::config::OutputConfig;

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// A missing directory can make "new/../settings" look absent during
// config loading, then resolve to a real file after create_dir_all.
pub(crate) fn prospective(path: &Path) -> io::Result<PathBuf> {
    let mut resolved = PathBuf::new();
    for part in std::env::current_dir()?.join(path).components() {
        if part == std::path::Component::ParentDir {
            if resolved.try_exists()? {
                resolved = resolved.canonicalize()?;
            }
            resolved.pop();
        } else {
            resolved.push(part);
        }
    }
    Ok(resolved)
}

fn destination(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("Expected an output file name")?;
    let dir = parent(path).canonicalize()?;
    Ok(dir.join(name))
}

fn existing(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                "Expected a regular file, found a directory, link or special file"
            );
            Ok(Some(meta))
        }
    }
}

pub(crate) fn destinations(
    output: &OutputConfig,
    sources: &[PathBuf],
) -> Result<(PathBuf, PathBuf)> {
    let resolve =
        |p: &Path| destination(p).with_context(|| format!("Invalid output path {}", p.display()));
    let types = resolve(&output.types_file)?;
    let commands = resolve(&output.commands_file)?;
    ensure!(
        types != commands,
        "Both outputs point to {}",
        types.display()
    );
    #[cfg(windows)]
    ensure!(
        types.components().next() == commands.components().next(),
        "TypeScript imports require output paths on the same drive"
    );
    let mut targets = Vec::new();
    for path in [&types, &commands] {
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        ensure!(
            !extension.eq_ignore_ascii_case("rs")
                && !extension.eq_ignore_ascii_case("toml")
                && !path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("Cargo.lock")),
            "Refusing to replace source or configuration file {}",
            path.display()
        );
        if existing(path)
            .with_context(|| format!("Invalid output {}", path.display()))?
            .is_some()
        {
            let handle = Handle::from_path(path)?;
            ensure!(
                !targets.contains(&handle),
                "Both outputs refer to the same file {}",
                path.display()
            );
            targets.push(handle);
        }
    }
    if !targets.is_empty() {
        for input in sources {
            let handle = Handle::from_path(input)
                .with_context(|| format!("Cannot check input {}", input.display()))?;
            ensure!(
                !targets.contains(&handle),
                "An output is also an input file: {}",
                input.display()
            );
        }
    }
    Ok((types, commands))
}

fn temp(
    path: &Path,
    content: &[u8],
    permissions: Option<&Permissions>,
) -> io::Result<NamedTempFile> {
    let mut builder = Builder::new();
    builder.prefix(".tauri-codegen-");
    #[cfg(unix)]
    if permissions.is_none() {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(Permissions::from_mode(0o666));
    }
    let mut staged = builder.tempfile_in(parent(path))?;
    staged.write_all(content)?;
    if let Some(permissions) = permissions {
        staged.as_file().set_permissions(permissions.clone())?;
    }
    staged.as_file().sync_all()?;
    Ok(staged)
}

struct Staged<'a> {
    path: &'a Path,
    content: &'a str,
    file: NamedTempFile,
    previous: Option<(Vec<u8>, Permissions)>,
}

impl<'a> Staged<'a> {
    fn prepare(path: &'a Path, content: &'a str) -> Result<Option<Self>> {
        let previous = if let Some(meta) = existing(path)? {
            let bytes = fs::read(path)?;
            if bytes == content.as_bytes() {
                return Ok(None);
            }
            ensure!(!meta.permissions().readonly(), "Output file is read-only");
            Some((bytes, meta.permissions()))
        } else {
            None
        };
        let file = temp(path, content.as_bytes(), previous.as_ref().map(|(_, p)| p))?;
        Ok(Some(Self {
            path,
            content,
            file,
            previous,
        }))
    }

    fn commit(self) -> Result<File> {
        let result = if let Some((bytes, mode)) = self.previous {
            let unchanged = existing(self.path)?.is_some_and(|meta| meta.permissions() == mode)
                && fs::read(self.path)? == bytes;
            ensure!(
                unchanged,
                "Output changed during generation: {}",
                self.path.display()
            );
            self.file.persist(self.path)
        } else {
            self.file.persist_noclobber(self.path)
        };
        result.with_context(|| format!("Failed to replace {}", self.path.display()))
    }
}

pub(crate) fn write_pair(types: (&Path, &str), commands: (&Path, &str)) -> Result<[bool; 2]> {
    let prepare = |(path, content)| {
        Staged::prepare(path, content).with_context(|| format!("Cannot stage {}", path.display()))
    };
    let first = prepare(types)?;
    let second = prepare(commands)?;
    let changed = [first.is_some(), second.is_some()];
    match (first, second) {
        (Some(first), Some(second)) => commit_pair(first, second)?,
        (Some(one), None) | (None, Some(one)) => {
            one.commit()?;
        }
        (None, None) => {}
    }
    Ok(changed)
}

fn commit_pair(first: Staged<'_>, second: Staged<'_>) -> Result<()> {
    let path = first.path;
    let backup = first
        .previous
        .as_ref()
        .map(|(contents, permissions)| temp(path, contents, Some(permissions)))
        .transpose()
        .with_context(|| format!("Cannot back up {}", path.display()))?;
    let content = first.content;
    let written = first.commit()?;
    if let Err(err) = second.commit() {
        restore(path, content, written, backup)
            .with_context(|| format!("{err:#}. Also failed to restore {}", path.display()))?;
        return Err(err);
    }
    Ok(())
}

fn restore(path: &Path, content: &str, written: File, backup: Option<NamedTempFile>) -> Result<()> {
    let unchanged = Handle::from_file(written).and_then(|ours| {
        Ok(Handle::from_path(path)? == ours && fs::read(path)? == content.as_bytes())
    });
    if !matches!(unchanged, Ok(true)) {
        if let Some(old) = backup {
            let saved = old.keep()?.1;
            bail!(
                "Output changed concurrently. Original saved at {}",
                saved.display()
            );
        }
        bail!("Output changed concurrently");
    }
    if let Some(old) = backup {
        if let Err(err) = old.persist(path) {
            let saved = err.file.keep()?.1;
            bail!("{}; original saved at {}", err.error, saved.display());
        }
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(crate) fn write_config(path: &Path, content: &str, replace: bool) -> Result<()> {
    if replace {
        if let Some(file) = Staged::prepare(path, content)? {
            file.commit()?;
        }
    } else {
        let staged = temp(path, content.as_bytes(), None)?;
        if let Err(err) = staged.persist_noclobber(path) {
            if err.error.kind() == io::ErrorKind::AlreadyExists {
                bail!(
                    "Configuration file already exists: {}. Use --force to overwrite.",
                    path.display()
                );
            }
            return Err(err.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_first_output_when_second_destination_appears_during_generation() {
        for initial in [Some("original"), None] {
            let dir = tempfile::tempdir().unwrap();
            let a = dir.path().join("types.ts");
            let b = dir.path().join("commands.ts");
            if let Some(original) = initial {
                fs::write(&a, original).unwrap();
            }
            let first = Staged::prepare(&a, "new types").unwrap().unwrap();
            let second = Staged::prepare(&b, "new commands").unwrap().unwrap();
            fs::write(&b, "other writer").unwrap();
            assert!(commit_pair(first, second).is_err());
            assert_eq!(fs::read_to_string(a).ok().as_deref(), initial);
            assert_eq!(fs::read_to_string(b).unwrap(), "other writer");
        }
    }

    #[test]
    fn a_concurrent_edit_to_an_existing_file_is_not_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("types.ts");
        let b = dir.path().join("commands.ts");
        fs::write(&a, "old types").unwrap();
        fs::write(&b, "old commands").unwrap();
        let first = Staged::prepare(&a, "new types").unwrap().unwrap();
        let second = Staged::prepare(&b, "new commands").unwrap().unwrap();
        fs::write(&b, "concurrent edit").unwrap();
        assert!(commit_pair(first, second).is_err());
        assert_eq!(fs::read_to_string(a).unwrap(), "old types");
        assert_eq!(fs::read_to_string(b).unwrap(), "concurrent edit");
    }
}
