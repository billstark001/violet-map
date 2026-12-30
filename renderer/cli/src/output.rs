//! Keep preview exports away from source directories and replace PNGs without
//! following a file link or truncating an existing hard link.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

pub fn outside(output: &Path, source: &Path) -> Result<()> {
    let output = std::path::absolute(output)?;
    let existing = output
        .ancestors()
        .find(|p| p.exists())
        .context("invalid output path")?;
    ensure!(
        !existing.canonicalize()?.starts_with(source.canonicalize()?),
        "output is within the input directory {}",
        source.display()
    );
    Ok(())
}

/// Check the replacement policy without opening an output for writing.
pub fn check_png(path: &Path) -> Result<()> {
    if path.try_exists()? {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "expected a regular PNG file"
        );
        let mut signature = [0; 8];
        fs::File::open(path)?.read_exact(&mut signature)?;
        ensure!(
            &signature == b"\x89PNG\r\n\x1a\n",
            "refusing to replace a non-PNG file"
        );
    }
    Ok(())
}

pub fn write_png(path: &Path, bytes: &[u8]) -> Result<()> {
    check_png(path)?;
    let tmp = path.with_extension(format!("{}.png.part", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(bytes);
    drop(file);
    if let Err(e) = result.and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(tmp);
        return Err(e.into());
    }
    Ok(())
}

#[test]
fn existing_input_and_link_are_preserved() -> Result<()> {
    let tmp = std::env::temp_dir().join(format!("violet-output-{}", std::process::id()));
    fs::create_dir(&tmp)?;
    let input = tmp.join("atlas.png");
    let alias = tmp.join("output.png");
    let signature = b"\x89PNG\r\n\x1a\n";
    fs::write(&input, signature)?;
    fs::hard_link(&input, &alias)?;
    assert!(outside(&tmp.join("new/subdir"), &tmp).is_err());
    write_png(&alias, b"changed")?;
    assert_eq!(fs::read(&input)?, signature);
    assert!(write_png(&alias, b"second").is_err());
    fs::remove_file(alias)?;
    fs::remove_file(input)?;
    fs::remove_dir(tmp)?;
    Ok(())
}
