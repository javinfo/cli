//! Walk a path for video files.

use std::path::{Path, PathBuf};

const VIDEO_EXT: &[&str] = &["mp4", "mkv", "avi", "wmv", "m4v", "ts", "iso", "webm"];

const SKIP_DIR: &[&str] = &["@eadir", "#recycle", "extrafanart", ".actors"];

pub fn find_videos(path: &Path) -> color_eyre::Result<Vec<PathBuf>> {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if path.is_file() {
        if is_video(&path) && !is_trailer(&path) {
            return Ok(vec![path]);
        }
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    walk(&path, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let entries = std::fs::read_dir(dir)?;
    for ent in entries {
        let ent = ent?;
        let p = ent.path();
        let name = ent.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if SKIP_DIR.iter().any(|d| name.eq_ignore_ascii_case(d)) {
                continue;
            }
            walk(&p, out)?;
            continue;
        }
        if is_video(&p) && !is_trailer(&p) {
            out.push(p);
        }
    }
    Ok(())
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXT.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn is_trailer(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    stem == "trailer" || stem.ends_with("-trailer")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_videos_skips_trailer() {
        let dir = std::env::temp_dir().join(format!("javinfo-nfo-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("extrafanart")).unwrap();
        fs::write(dir.join("SSIS-001.mp4"), b"").unwrap();
        fs::write(dir.join("SSIS-001-trailer.mp4"), b"").unwrap();
        fs::write(dir.join("notes.txt"), b"").unwrap();
        fs::write(dir.join("extrafanart").join("fanart1.jpg"), b"").unwrap();
        let found = find_videos(&dir).unwrap();
        let names: Vec<_> = found
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, ["SSIS-001.mp4"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
