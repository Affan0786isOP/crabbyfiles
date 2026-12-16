//! Built-in demo catalog so the UI can be exercised (and screenshot-
//! tested) without a real music folder. Every path lives under
//! `/demo/` and the UI labels the catalog "Demo data" — these are
//! not real files and nothing here claims otherwise.

use std::path::PathBuf;

use crate::library::Library;
use crate::playlist::Playlist;
use crate::subtitles::{SubtitleFormat, SubtitleTrack};
use crate::track::{MediaKind, Track};

fn track(
    path: &str,
    title: &str,
    artist: &str,
    album: &str,
    genre: &str,
    year: u32,
    track_no: u32,
    duration: f64,
) -> Track {
    let path = PathBuf::from(path);
    let kind = crate::track::classify_path(&path).unwrap_or(MediaKind::Audio);
    Track {
        id: 0,
        path,
        kind,
        title: title.into(),
        artist: artist.into(),
        album: album.into(),
        genre: genre.into(),
        year: Some(year),
        track_no: Some(track_no),
        duration_secs: Some(duration),
        size_bytes: 0,
        subtitles: Vec::new(),
        cover: None,
    }
}

pub fn demo_library() -> (Library, Vec<Playlist>) {
    let mut lib = Library::new();
    let rows = [
        (
            "/demo/music/Kind of Blue/01 - So What.flac",
            "So What",
            "Miles Davis",
            "Kind of Blue",
            "Jazz",
            1959,
            1,
            545.0,
        ),
        (
            "/demo/music/Kind of Blue/03 - Blue in Green.flac",
            "Blue in Green",
            "Miles Davis",
            "Kind of Blue",
            "Jazz",
            1959,
            3,
            327.0,
        ),
        (
            "/demo/music/Kind of Blue/05 - Flamenco Sketches.flac",
            "Flamenco Sketches",
            "Miles Davis",
            "Kind of Blue",
            "Jazz",
            1959,
            5,
            566.0,
        ),
        (
            "/demo/music/I Put a Spell on You/01 - I Put a Spell on You.mp3",
            "I Put a Spell on You",
            "Nina Simone",
            "I Put a Spell on You",
            "Soul",
            1965,
            1,
            154.0,
        ),
        (
            "/demo/music/I Put a Spell on You/07 - Feeling Good.mp3",
            "Feeling Good",
            "Nina Simone",
            "I Put a Spell on You",
            "Soul",
            1965,
            7,
            177.0,
        ),
        (
            "/demo/music/A Love Supreme/01 - Acknowledgement.flac",
            "Acknowledgement",
            "John Coltrane",
            "A Love Supreme",
            "Jazz",
            1965,
            1,
            443.0,
        ),
        (
            "/demo/music/Rumours/02 - Dreams.mp3",
            "Dreams",
            "Fleetwood Mac",
            "Rumours",
            "Rock",
            1977,
            2,
            254.0,
        ),
        (
            "/demo/music/Rumours/04 - Go Your Own Way.mp3",
            "Go Your Own Way",
            "Fleetwood Mac",
            "Rumours",
            "Rock",
            1977,
            4,
            218.0,
        ),
        (
            "/demo/music/Discovery/04 - Harder Better Faster Stronger.mp3",
            "Harder, Better, Faster, Stronger",
            "Daft Punk",
            "Discovery",
            "Electronic",
            2001,
            4,
            224.0,
        ),
        (
            "/demo/music/Discovery/01 - One More Time.mp3",
            "One More Time",
            "Daft Punk",
            "Discovery",
            "Electronic",
            2001,
            1,
            320.0,
        ),
    ];
    let mut ids = Vec::new();
    for (path, title, artist, album, genre, year, no, dur) in rows {
        ids.push(lib.insert(track(path, title, artist, album, genre, year, no, dur)));
    }

    // Two demo videos; one carries sidecar subtitle tracks.
    let mut film = track(
        "/demo/video/The Quiet Harbor (2024).mkv",
        "The Quiet Harbor",
        "",
        "",
        "Drama",
        2024,
        0,
        6420.0,
    );
    film.subtitles = vec![
        SubtitleTrack {
            language: "en".into(),
            label: "English (SRT)".into(),
            format: SubtitleFormat::Srt,
            path: Some(PathBuf::from("/demo/video/The Quiet Harbor (2024).en.srt")),
            embedded_track: None,
            forced: false,
            hearing_impaired: false,
        },
        SubtitleTrack {
            language: "es".into(),
            label: "Spanish (SRT)".into(),
            format: SubtitleFormat::Srt,
            path: Some(PathBuf::from("/demo/video/The Quiet Harbor (2024).es.srt")),
            embedded_track: None,
            forced: false,
            hearing_impaired: false,
        },
    ];
    let film_id = lib.insert(film);
    let doc = track(
        "/demo/video/Deep Sea Survey - Episode 2.mp4",
        "Deep Sea Survey - Episode 2",
        "",
        "Deep Sea Survey",
        "Documentary",
        2023,
        2,
        3120.0,
    );
    let doc_id = lib.insert(doc);

    let mut evening = Playlist::new("Evening Jazz");
    for id in [ids[0], ids[1], ids[4], ids[5]] {
        evening.add(id, false);
    }
    let mut watch = Playlist::new("Watch Later");
    watch.add(film_id, false);
    watch.add(doc_id, false);
    (lib, vec![evening, watch])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Query;

    #[test]
    fn demo_catalog_shape() {
        let (lib, playlists) = demo_library();
        assert_eq!(lib.count_kind(MediaKind::Audio), 10);
        assert_eq!(lib.count_kind(MediaKind::Video), 2);
        assert_eq!(playlists.len(), 2);
        let hits = lib.search(&Query::text("miles"));
        assert_eq!(hits.len(), 3);
        let film = lib
            .tracks()
            .iter()
            .find(|t| t.title == "The Quiet Harbor")
            .unwrap();
        assert_eq!(film.subtitles.len(), 2);
    }
}
