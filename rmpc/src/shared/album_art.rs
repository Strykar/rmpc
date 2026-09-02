use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rmpc_mpd::mpd_client::AlbumArtOrder;

use crate::{
    config::{album_art::ImageMethod, tabs::PaneType},
    ctx::Ctx,
    shared::{events::WorkRequest, mpd_client_ext::MpdClientExt as _, mpd_query::MpdQueryResult},
};

pub const ALBUM_ART: &str = "album_art";

/// A single slideshow image, either already downloaded from MPD or a local
/// file read lazily when the slide is displayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtSlide {
    Bytes(Arc<Vec<u8>>),
    File(PathBuf),
}

/// Merges album art from MPD (embedded and cover file) and image files found
/// in the song's directory into a deduplicated slide list. Callers pass
/// `albumart` only when no directory files were discovered as the cover file
/// is one of them.
pub fn assemble_slides(
    embedded: Option<Vec<u8>>,
    albumart: Option<Vec<u8>>,
    files: Vec<PathBuf>,
    order: AlbumArtOrder,
) -> Vec<ArtSlide> {
    let embedded = match order {
        AlbumArtOrder::FileOnly => None,
        _ => embedded.map(Arc::new),
    };
    let albumart = match order {
        AlbumArtOrder::EmbeddedOnly => None,
        _ => albumart
            .filter(|art| embedded.as_ref().is_none_or(|embedded| ***embedded != *art))
            .map(Arc::new),
    };
    let files = if matches!(order, AlbumArtOrder::EmbeddedOnly) {
        Vec::new()
    } else {
        let files = files
            .into_iter()
            .filter(|file| embedded.as_ref().is_none_or(|embedded| !file_matches(file, embedded)))
            .collect();
        dedupe_files_by_content(files).into_iter().map(ArtSlide::File).collect()
    };

    let embedded = embedded.map(ArtSlide::Bytes);
    let albumart = albumart.map(ArtSlide::Bytes);

    match order {
        AlbumArtOrder::EmbeddedFirst | AlbumArtOrder::EmbeddedOnly => {
            embedded.into_iter().chain(albumart).chain(files).collect()
        }
        AlbumArtOrder::FileFirst | AlbumArtOrder::FileOnly => {
            albumart.into_iter().chain(files).chain(embedded).collect()
        }
    }
}

fn file_matches(file: &Path, bytes: &[u8]) -> bool {
    std::fs::metadata(file).is_ok_and(|m| m.len() == bytes.len() as u64)
        && std::fs::read(file).is_ok_and(|contents| contents == bytes)
}

/// Drops files whose content is identical to an earlier file, keeping the
/// first occurrence. Albums commonly carry byte-identical copies of the same
/// cover in every disc directory or behind differently named symlinks. Files
/// are read only when their sizes collide.
fn dedupe_files_by_content(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut kept: Vec<(PathBuf, u64, Option<Vec<u8>>)> = Vec::new();

    'candidates: for file in files {
        let size = std::fs::metadata(&file).map_or(0, |m| m.len());
        if size > 0 {
            let mut contents: Option<Vec<u8>> = None;
            for (kept_path, kept_size, kept_contents) in &mut kept {
                if *kept_size != size {
                    continue;
                }
                if kept_contents.is_none() {
                    *kept_contents = std::fs::read(&*kept_path).ok();
                }
                if contents.is_none() {
                    contents = std::fs::read(&file).ok();
                }
                if let (Some(kept_contents), Some(contents)) =
                    (kept_contents.as_ref(), contents.as_ref())
                    && kept_contents == contents
                {
                    continue 'candidates;
                }
            }
        }
        kept.push((file, size, None));
    }

    kept.into_iter().map(|(path, ..)| path).collect()
}

const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp"];
const COVER_STEMS: &[&str] = &["cover", "folder", "front"];
const ARTWORK_DIRS: &[&str] = &["cover", "covers", "art", "artwork", "scans"];

/// Finds image files related to the given song by scanning its directory in
/// the music library. For songs inside a disc subdirectory (CD1, Disc 2, ...)
/// the album directory and sibling disc directories are scanned as well.
pub fn discover_directory_images(music_dir: &Path, song_uri: &str) -> Vec<PathBuf> {
    let mut dir = music_dir.join(song_uri);
    dir.pop();

    // a "directory" that is a file on disk is a virtual cue sheet directory
    if dir.is_file() {
        dir.pop();
    }

    if !dir.is_dir() {
        return Vec::new();
    }

    let mut result = list_images_and_artwork_dirs(&dir);

    if is_disc_directory(&dir)
        && let Some(parent) = dir.parent()
    {
        result.extend(list_images_and_artwork_dirs(parent));

        let mut siblings: Vec<PathBuf> = std::fs::read_dir(parent)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir() && *path != dir && is_disc_directory(path))
                    .collect()
            })
            .unwrap_or_default();
        siblings.sort();

        for sibling in siblings {
            result.extend(list_images_and_artwork_dirs(&sibling));
        }
    }

    result
}

/// Lists images in the given directory followed by images in its immediate
/// artwork subdirectories (Cover, Scans, ...).
fn list_images_and_artwork_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut result = list_images(dir);

    let mut artwork_dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_dir() && is_artwork_directory(path))
                .collect()
        })
        .unwrap_or_default();
    artwork_dirs.sort();

    for artwork_dir in artwork_dirs {
        result.extend(list_images(&artwork_dir));
    }

    result
}

/// Matches directory names commonly used to store album artwork.
fn is_artwork_directory(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| ARTWORK_DIRS.iter().any(|a| name.eq_ignore_ascii_case(a)))
}

/// Lists image files in the given directory, cover-named files first, the
/// rest in alphabetical order.
fn list_images(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut images: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| IMAGE_EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
        })
        .collect();

    images.sort_by_cached_key(|path| {
        let is_cover = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| COVER_STEMS.iter().any(|c| stem.eq_ignore_ascii_case(c)));
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_lowercase)
            .unwrap_or_default();
        (!is_cover, name)
    });

    images
}

/// Matches directory names like "CD1", "Disc 2" or "disk-3".
fn is_disc_directory(dir: &Path) -> bool {
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.to_lowercase();
    let Some(rest) = ["cd", "disc", "disk"].iter().find_map(|p| name.strip_prefix(p)) else {
        return false;
    };
    let digits = rest.trim_start_matches([' ', '.', '_', '-']);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// returns none if album art is supposed to be hidden
pub fn fetch_album_art(ctx: &Ctx) -> Option<()> {
    if matches!(ctx.config.album_art.method, ImageMethod::None) {
        return None;
    }

    let current_song = ctx.current_song()?;

    if let Some(loader) = &ctx.config.album_art.custom_loader {
        ctx.work_sender
            .send(WorkRequest::LoadAlbumArt {
                file: current_song.file.clone(),
                loader: loader.clone(),
            })
            .ok();
        return Some(());
    }

    let disabled_protos = &ctx.config.album_art.disabled_protocols;
    let song_uri = current_song.file.as_str();
    if disabled_protos.iter().any(|proto| song_uri.starts_with(proto)) {
        log::debug!(uri = song_uri; "Not downloading album art because the protocol is disabled");
        return None;
    }

    let song_uri = song_uri.to_owned();
    request_album_art_from_mpd(song_uri, ctx);

    Some(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod assembly_tests {
    use std::sync::Arc;

    use rmpc_mpd::mpd_client::AlbumArtOrder;

    use super::{ArtSlide, assemble_slides, discovery_tests::TempMusicDir};

    fn bytes(data: &[u8]) -> ArtSlide {
        ArtSlide::Bytes(Arc::new(data.to_vec()))
    }

    #[test]
    fn identical_embedded_and_albumart_dedupe_to_one_slide() {
        let slides = assemble_slides(
            Some(b"same".to_vec()),
            Some(b"same".to_vec()),
            Vec::new(),
            AlbumArtOrder::EmbeddedFirst,
        );

        assert_eq!(slides, vec![bytes(b"same")]);
    }

    #[test]
    fn embedded_first_puts_embedded_before_albumart() {
        let slides = assemble_slides(
            Some(b"embedded".to_vec()),
            Some(b"file".to_vec()),
            Vec::new(),
            AlbumArtOrder::EmbeddedFirst,
        );

        assert_eq!(slides, vec![bytes(b"embedded"), bytes(b"file")]);
    }

    #[test]
    fn file_first_puts_albumart_before_embedded() {
        let slides = assemble_slides(
            Some(b"embedded".to_vec()),
            Some(b"file".to_vec()),
            Vec::new(),
            AlbumArtOrder::FileFirst,
        );

        assert_eq!(slides, vec![bytes(b"file"), bytes(b"embedded")]);
    }

    #[test]
    fn embedded_only_ignores_albumart_and_files() {
        let music = TempMusicDir::new();
        music.touch("Album/cover.jpg");

        let slides = assemble_slides(
            Some(b"embedded".to_vec()),
            Some(b"file".to_vec()),
            vec![music.path().join("Album/cover.jpg")],
            AlbumArtOrder::EmbeddedOnly,
        );

        assert_eq!(slides, vec![bytes(b"embedded")]);
    }

    #[test]
    fn file_only_ignores_embedded() {
        let music = TempMusicDir::new();
        music.touch("Album/cover.jpg");
        let cover = music.path().join("Album/cover.jpg");

        let slides = assemble_slides(
            Some(b"embedded".to_vec()),
            None,
            vec![cover.clone()],
            AlbumArtOrder::FileOnly,
        );

        assert_eq!(slides, vec![ArtSlide::File(cover)]);
    }

    #[test]
    fn embedded_first_puts_embedded_before_directory_files() {
        let music = TempMusicDir::new();
        music.touch("Album/cover.jpg");
        music.touch("Album/back.jpg");
        let cover = music.path().join("Album/cover.jpg");
        let back = music.path().join("Album/back.jpg");

        let slides = assemble_slides(
            Some(b"embedded".to_vec()),
            None,
            vec![cover.clone(), back.clone()],
            AlbumArtOrder::EmbeddedFirst,
        );

        assert_eq!(slides, vec![bytes(b"embedded"), ArtSlide::File(cover), ArtSlide::File(back),]);
    }

    #[test]
    fn files_with_identical_content_are_deduped() {
        let music = TempMusicDir::new();
        music.write("Album/front.jpg", b"same-image");
        music.write("Album/CD2/copy.jpg", b"same-image");
        music.write("Album/back.jpg", b"different-image");
        let front = music.path().join("Album/front.jpg");
        let back = music.path().join("Album/back.jpg");

        let slides = assemble_slides(
            None,
            None,
            vec![front.clone(), back.clone(), music.path().join("Album/CD2/copy.jpg")],
            AlbumArtOrder::EmbeddedFirst,
        );

        assert_eq!(slides, vec![ArtSlide::File(front), ArtSlide::File(back)]);
    }

    #[test]
    fn file_with_same_content_as_embedded_is_deduped() {
        let music = TempMusicDir::new();
        music.write("Album/cover.jpg", b"embedded");
        music.touch("Album/back.jpg");
        let back = music.path().join("Album/back.jpg");

        let slides = assemble_slides(
            Some(b"embedded".to_vec()),
            None,
            vec![music.path().join("Album/cover.jpg"), back.clone()],
            AlbumArtOrder::EmbeddedFirst,
        );

        assert_eq!(slides, vec![bytes(b"embedded"), ArtSlide::File(back)]);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod discovery_tests {
    use std::{
        fs::{File, create_dir_all},
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::discover_directory_images;

    pub(crate) struct TempMusicDir(PathBuf);

    impl TempMusicDir {
        pub(crate) fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "rmpc_slideshow_test_{}_{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }

        pub(crate) fn touch(&self, relative: &str) {
            let path = self.0.join(relative);
            create_dir_all(path.parent().unwrap()).unwrap();
            File::create(path).unwrap();
        }

        pub(crate) fn write(&self, relative: &str, contents: &[u8]) {
            let path = self.0.join(relative);
            create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
    }

    impl Drop for TempMusicDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn relative(music_dir: &Path, paths: Vec<PathBuf>) -> Vec<String> {
        paths
            .into_iter()
            .map(|p| p.strip_prefix(music_dir).unwrap().to_str().unwrap().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn finds_only_image_files_with_cover_names_first() {
        let music = TempMusicDir::new();
        music.touch("Album/song.flac");
        music.touch("Album/back.png");
        music.touch("Album/cover.jpg");
        music.touch("Album/notes.txt");
        music.touch("Album/booklet.pdf");
        music.touch("Album/artwork.WEBP");

        let result = discover_directory_images(music.path(), "Album/song.flac");

        assert_eq!(relative(music.path(), result), vec![
            "Album/cover.jpg",
            "Album/artwork.WEBP",
            "Album/back.png",
        ]);
    }

    #[test]
    fn returns_empty_for_missing_directory() {
        let music = TempMusicDir::new();

        let result = discover_directory_images(music.path(), "Nonexistent/song.flac");

        assert!(result.is_empty());
    }

    #[test]
    fn walks_up_for_virtual_cue_directories() {
        let music = TempMusicDir::new();
        music.touch("Album/album.cue");
        music.touch("Album/cover.jpg");

        let result = discover_directory_images(music.path(), "Album/album.cue/track0001");

        assert_eq!(relative(music.path(), result), vec!["Album/cover.jpg"]);
    }

    #[test]
    fn scans_parent_and_sibling_discs_for_disc_directories() {
        let music = TempMusicDir::new();
        music.touch("Album/CD1/song.flac");
        music.touch("Album/CD1/cover.jpg");
        music.touch("Album/CD2/cover.jpg");
        music.touch("Album/front.jpg");
        music.touch("Album/booklet.png");
        music.touch("Album/Bonus Material/other.jpg");

        let result = discover_directory_images(music.path(), "Album/CD1/song.flac");

        assert_eq!(relative(music.path(), result), vec![
            "Album/CD1/cover.jpg",
            "Album/front.jpg",
            "Album/booklet.png",
            "Album/CD2/cover.jpg",
        ]);
    }

    #[test]
    fn scans_artwork_subdirectories() {
        let music = TempMusicDir::new();
        music.touch("Album/song.flac");
        music.touch("Album/front.jpg");
        music.touch("Album/Cover/Back.jpg");
        music.touch("Album/Cover/Full.jpg");
        music.touch("Album/Other/ignored.jpg");

        let result = discover_directory_images(music.path(), "Album/song.flac");

        assert_eq!(relative(music.path(), result), vec![
            "Album/front.jpg",
            "Album/Cover/Back.jpg",
            "Album/Cover/Full.jpg",
        ]);
    }

    #[test]
    fn scans_artwork_subdirectory_of_parent_for_disc_directories() {
        let music = TempMusicDir::new();
        music.touch("Album/CD1/song.flac");
        music.touch("Album/CD1/cover.jpg");
        music.touch("Album/Cover/CD1.jpg");
        music.touch("Album/Cover/CD2.jpg");

        let result = discover_directory_images(music.path(), "Album/CD1/song.flac");

        assert_eq!(relative(music.path(), result), vec![
            "Album/CD1/cover.jpg",
            "Album/Cover/CD1.jpg",
            "Album/Cover/CD2.jpg",
        ]);
    }

    #[test]
    fn plain_directories_do_not_scan_parents() {
        let music = TempMusicDir::new();
        music.touch("Artist/Album/song.flac");
        music.touch("Artist/Album/cover.jpg");
        music.touch("Artist/unrelated.jpg");

        let result = discover_directory_images(music.path(), "Artist/Album/song.flac");

        assert_eq!(relative(music.path(), result), vec!["Artist/Album/cover.jpg"]);
    }
}

pub fn request_album_art_from_mpd(file: String, ctx: &Ctx) {
    let order = ctx.config.album_art.order;
    let slideshow = ctx.config.album_art.slideshow.clone();
    ctx.query().id(ALBUM_ART).replace_id(ALBUM_ART).target(PaneType::AlbumArt).query(move |client| {
            let start = std::time::Instant::now();
            log::debug!(file = file.as_str(); "Searching for album art");

            let slides = if slideshow.enabled {
                let slides =
                    client.find_album_art_slides(&file, order, slideshow.include_directory)?;
                log::debug!(elapsed:? = start.elapsed(), count = slides.len(); "Found album art slides");
                slides
            } else {
                let result = client.find_album_art(&file, order)?;
                log::debug!(elapsed:? = start.elapsed(), size = result.as_ref().map(|v|v.len()); "Found album art");
                result.map_or_else(Vec::new, |bytes| vec![ArtSlide::Bytes(Arc::new(bytes))])
            };

            Ok(MpdQueryResult::AlbumArt(slides))
        });
}
