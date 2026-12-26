//! Finds the content packs.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

/// The pack that ships with the game, in the assets folder.
const BASE: &str = "base";

/// The packs to load. `chosen` is what the user asked for instead of the usual places: next to
/// the executable, or in the repository that it was built in.
pub fn packs(chosen: Option<&Path>) -> Result<Vec<PathBuf>> {
    if let Some(folder) = chosen {
        let base = folder.join(BASE);
        if !is_pack(&base) {
            bail!("{} is not a content pack", base.display());
        }
        return Ok(vec![base]);
    }
    let executable = std::env::current_exe().context("where is this program?")?;
    let base = find(&executable).with_context(|| {
        format!(
            "no assets next to {}. Name their folder with --assets",
            executable.display()
        )
    })?;
    Ok(vec![base])
}

fn find(executable: &Path) -> Option<PathBuf> {
    let beside = executable.parent()?.join("assets").join(BASE);
    if is_pack(&beside) {
        return Some(beside);
    }
    let workspace = |folder: &&Path| folder.join("Cargo.lock").is_file();
    // Cargo says where the sources are, in case the executable lies elsewhere.
    let sources = std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from);
    let repository = (executable.ancestors().find(workspace))
        .or_else(|| sources.as_deref()?.ancestors().find(workspace))?;
    Some(repository.join("assets").join(BASE)).filter(|base| is_pack(base))
}

fn is_pack(folder: &Path) -> bool {
    folder.join("data").is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn looks_next_to_the_executable_and_then_in_the_repository() {
        let root = tempfile::tempdir().unwrap();
        let repository = root.path().join("assets/base");
        let folder = root.path().join("target/release");
        let executable = folder.join("outcrop");
        fs::create_dir_all(repository.join("data")).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(root.path().join("Cargo.lock"), "").unwrap();
        assert_eq!(find(&executable), Some(repository));

        let beside = folder.join("assets/base");
        fs::create_dir_all(beside.join("data")).unwrap();
        assert_eq!(find(&executable), Some(beside));
    }

    #[test]
    fn a_wrong_choice_is_an_error_and_not_replaced() {
        let root = tempfile::tempdir().unwrap();
        let error = packs(Some(root.path())).unwrap_err();
        assert!(error.to_string().contains("base"), "{error}");
        fs::create_dir_all(root.path().join("base/data")).unwrap();
        assert_eq!(
            packs(Some(root.path())).unwrap(),
            [root.path().join("base")]
        );
    }
}
