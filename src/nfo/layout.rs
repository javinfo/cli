//! Output paths for NFO, artwork, trailer, torrents.

use std::path::{Path, PathBuf};

use super::code::ParsedCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    Off,
    Default,
    Torrent,
}

impl WriteMode {
    pub fn organizes(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub fn torrents(self) -> bool {
        matches!(self, Self::Torrent)
    }
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub dir: PathBuf,
    pub stem: String,
    pub nfo: PathBuf,
    pub poster: PathBuf,
    pub fanart: PathBuf,
    pub thumb: PathBuf,
    pub trailer: PathBuf,
    pub extrafanart_dir: PathBuf,
    pub exclusive_folder: bool,
    /// Where to move the video when `--write` is on. None if already there.
    pub move_video_to: Option<PathBuf>,
}

impl Layout {
    pub fn extrafanart(&self, index: usize) -> PathBuf {
        if self.exclusive_folder {
            self.extrafanart_dir.join(format!("fanart{index}.jpg"))
        } else {
            self.extrafanart_dir
                .join(format!("{}-fanart{index}.jpg", self.stem))
        }
    }

    pub fn torrent_file(&self, name: &str, torrent: bool) -> PathBuf {
        let ext = if torrent { "torrent" } else { "magnet" };
        self.dir.join(format!("{}-{name}.{ext}", self.stem))
    }
}

pub fn plan(
    video: &Path,
    scan_root: &Path,
    parsed: &ParsedCode,
    dvd_id: &str,
    mode: WriteMode,
) -> Layout {
    let ext = video
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4");
    let parent = video.parent().unwrap_or(Path::new("."));
    let already = parent_is_code(parent, dvd_id);
    let organize = mode.organizes() && !already && parent_is_scan_root(parent, scan_root);

    let (dir, stem, exclusive, move_to) = if organize {
        let dir = parent.join(dvd_id);
        let stem = canonical_stem(dvd_id, parsed.part.as_deref());
        let dest = dir.join(format!("{stem}.{ext}"));
        let move_to = if dest == video { None } else { Some(dest) };
        (dir, stem, true, move_to)
    } else if already && mode.organizes() {
        let stem = canonical_stem(dvd_id, parsed.part.as_deref());
        let dest = parent.join(format!("{stem}.{ext}"));
        let move_to = if dest == video { None } else { Some(dest) };
        (parent.to_path_buf(), stem, true, move_to)
    } else if already {
        let stem = video
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(dvd_id)
            .to_string();
        (parent.to_path_buf(), stem, true, None)
    } else {
        let stem = video
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(dvd_id)
            .to_string();
        (parent.to_path_buf(), stem, false, None)
    };

    let (poster, fanart, thumb, trailer) = if exclusive {
        (
            dir.join("poster.jpg"),
            dir.join("fanart.jpg"),
            dir.join("landscape.jpg"),
            dir.join("trailer.mp4"),
        )
    } else {
        (
            dir.join(format!("{stem}-poster.jpg")),
            dir.join(format!("{stem}-fanart.jpg")),
            dir.join(format!("{stem}-thumb.jpg")),
            dir.join(format!("{stem}-trailer.mp4")),
        )
    };

    let nfo_stem = move_to
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or(stem.as_str());
    let nfo = dir.join(format!("{nfo_stem}.nfo"));

    Layout {
        dir: dir.clone(),
        stem,
        nfo,
        poster,
        fanart,
        thumb,
        trailer,
        extrafanart_dir: dir.join("extrafanart"),
        exclusive_folder: exclusive,
        move_video_to: move_to,
    }
}

fn canonical_stem(dvd_id: &str, part: Option<&str>) -> String {
    match part {
        Some(p) => format!("{dvd_id}-{p}"),
        None => dvd_id.to_string(),
    }
}

fn parent_is_code(parent: &Path, dvd_id: &str) -> bool {
    parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(dvd_id))
}

fn parent_is_scan_root(parent: &Path, scan_root: &Path) -> bool {
    let p = parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf());
    let r = scan_root
        .canonicalize()
        .unwrap_or_else(|_| scan_root.to_path_buf());
    p == r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nfo::code::ParsedCode;
    use std::path::PathBuf;

    fn parsed(code: &str, part: Option<&str>) -> ParsedCode {
        ParsedCode {
            code: code.into(),
            part: part.map(str::to_string),
        }
    }

    #[test]
    fn write_modes() {
        assert!(WriteMode::Torrent.organizes());
        assert!(WriteMode::Torrent.torrents());
        assert!(!WriteMode::Default.torrents());
        assert!(!WriteMode::Off.organizes());
    }

    #[test]
    fn flat_keeps_stem() {
        let root = PathBuf::from("/lib");
        let video = root.join("[SSIS-001] foo 1080p.mp4");
        let l = plan(&video, &root, &parsed("SSIS-001", None), "SSIS-001", WriteMode::Off);
        assert!(l.nfo.ends_with("[SSIS-001] foo 1080p.nfo"));
        assert!(l.poster.ends_with("[SSIS-001] foo 1080p-poster.jpg"));
        assert!(l.trailer.ends_with("[SSIS-001] foo 1080p-trailer.mp4"));
        assert!(l.move_video_to.is_none());
        assert!(!l.exclusive_folder);
    }

    #[test]
    fn write_default_folders_and_renames() {
        let root = PathBuf::from("/lib");
        let video = root.join("[SSIS-001] foo.mp4");
        let l = plan(
            &video,
            &root,
            &parsed("SSIS-001", None),
            "SSIS-001",
            WriteMode::Default,
        );
        assert_eq!(l.dir, root.join("SSIS-001"));
        assert_eq!(l.move_video_to.as_deref(), Some(root.join("SSIS-001/SSIS-001.mp4").as_path()));
        assert!(l.poster.ends_with("poster.jpg"));
        assert!(l.nfo.ends_with("SSIS-001.nfo"));
        assert!(l.exclusive_folder);
    }

    #[test]
    fn write_torrent_includes_rename() {
        let root = PathBuf::from("/lib");
        let video = root.join("foo.mp4");
        let l = plan(
            &video,
            &root,
            &parsed("SSIS-001", None),
            "SSIS-001",
            WriteMode::Torrent,
        );
        assert!(l.move_video_to.is_some());
        assert!(l.torrent_file("sukebei", true).ends_with("SSIS-001-sukebei.torrent"));
    }

    #[test]
    fn already_foldered_does_not_nest() {
        let root = PathBuf::from("/lib");
        let video = root.join("SSIS-001").join("movie.mp4");
        let l = plan(
            &video,
            &root,
            &parsed("SSIS-001", None),
            "SSIS-001",
            WriteMode::Default,
        );
        assert_eq!(l.dir, root.join("SSIS-001"));
        assert_eq!(
            l.move_video_to.as_deref(),
            Some(root.join("SSIS-001/SSIS-001.mp4").as_path())
        );
    }

    #[test]
    fn keeps_part_suffix() {
        let root = PathBuf::from("/lib");
        let video = root.join("SSIS-001-uncensored-cd1.mkv");
        let l = plan(
            &video,
            &root,
            &parsed("SSIS-001", Some("cd1")),
            "SSIS-001",
            WriteMode::Default,
        );
        assert!(
            l.move_video_to
                .unwrap()
                .ends_with("SSIS-001/SSIS-001-cd1.mkv")
        );
    }
}
