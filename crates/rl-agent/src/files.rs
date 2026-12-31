//! New files below one folder, for callers where a model or a page chooses the name.
use anyhow::{Context as _, Result, bail};
use std::path::{Component, Path, PathBuf};

/// Why a tool writes no file
pub const NO_FOLDER: &str = "the server has no folder for files, which is given at its start with --output-dir <DIR>";
/// Windows opens a device for names like CON or nul.txt, takes what follows a colon for a hidden part of a file, and drops dots and spaces at the end.
fn windows_name(name: &str) -> bool {
    name.split(['/', '\\']).filter(|p| !matches!(*p, "" | ".")).all(|p| {
        let stem = p.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let device = matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || ["COM", "LPT"].iter().any(|d| stem.strip_prefix(d).is_some_and(|n| { let mut c = n.chars(); matches!(c.next(), Some('0'..='9' | '¹' | '²' | '³')) && c.next().is_none() }));
        !device && !p.ends_with(['.', ' ']) && !p.contains(|c: char| c < ' ' || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    })
}
/// A new file below `root`; an empty one stands for no folder at all. Never replaces one. `own`: only the user may read it. Gives the path below the folder.
pub async fn store(root: &Path, name: &str, data: &[u8], own: bool) -> Result<PathBuf> {
    if root.as_os_str().is_empty() { bail!("no file was written: {NO_FOLDER}") }
    let p = Path::new(name);
    if name.is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) { bail!("\"{name}\" is not below the output folder; give a relative path without ..") }
    if cfg!(windows) && !windows_name(name) { bail!("\"{name}\" is no name for a file on Windows") }
    let root = root.canonicalize().context("the output folder does not exist")?;
    let full = root.join(p);
    let parent = full.parent().context("bad path")?;
    // A link inside the folder may lead out of it: check the part that exists before making the rest.
    let there = parent.ancestors().find(|a| a.exists()).context("bad path")?.canonicalize()?;
    if !there.starts_with(&root) { bail!("\"{name}\" is not below the output folder") }
    tokio::fs::create_dir_all(parent).await?;
    let mut o = tokio::fs::OpenOptions::new();
    #[cfg(unix)] if own { o.mode(0o600); }
    #[cfg(not(unix))] let _ = own;
    let mut f = o.write(true).create_new(true).open(&full).await.map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { anyhow::anyhow!("the file {name} exists already") } else { e.into() })?;
    tokio::io::AsyncWriteExt::write_all(&mut f, data).await?;
    tokio::io::AsyncWriteExt::flush(&mut f).await?;
    Ok(p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn names_that_windows_takes_for_something_else() {
        for n in ["CON", "nul.txt", "a/com1", "LPT9.log", "COM\u{b9}", "conin$", "a.txt:hidden", "a.", "b ", "x/ /y", "what?.txt", "a\tb"] { assert!(!windows_name(n), "{n:?}"); }
        for n in ["a.txt", "./a/b.png", "a\\b.txt", "console.txt", "com10", "com", "nullable", ".env", "Ü ß.md"] { assert!(windows_name(n), "{n:?}"); }
    }
}
