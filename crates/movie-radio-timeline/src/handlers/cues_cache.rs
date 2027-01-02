//! Metadata binding cached dialogue cues to the source media.

use std::path::{Path, PathBuf};

use movie_radio_goap::production::InputIdentity;

pub(super) const CUE_CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct CueCacheMeta {
    pub schema_version: u32,
    pub origin: String,
    pub media: InputIdentity,
    #[serde(default)]
    pub media_modified_unix_ns: u64,
    pub language: Option<String>,
    pub evidence_floor_bits: u32,
    #[serde(default)]
    pub audio_track: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CacheCheck {
    Hit,
    NoCues,
    MissingMetadata,
    UnreadableMetadata,
    StaleMetadata,
    SettingsMismatch,
    MediaChanged,
    MetadataOnly,
    ContentChanged,
    NoMedia,
}

impl CacheCheck {
    pub(super) fn is_hit(self) -> bool {
        matches!(self, Self::Hit)
    }
}

pub(super) fn media_modified_unix_ns(path: &Path) -> u64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| {
            duration.as_nanos().min(u64::MAX as u128) as u64
        })
}

fn cache_meta_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".origin.json");
    PathBuf::from(name)
}

pub(super) fn write_cache_meta(
    path: &Path,
    origin: &str,
    movie: &Path,
    media: Option<&InputIdentity>,
    language: Option<&str>,
    evidence_floor: f32,
    audio_track: Option<usize>,
) {
    let Some(media) = media else {
        tracing::warn!(
            cache = %path.display(),
            "cannot bind dialogue cue cache to media"
        );
        return;
    };
    let meta = CueCacheMeta {
        schema_version: CUE_CACHE_SCHEMA_VERSION,
        origin: origin.to_string(),
        media: media.clone(),
        media_modified_unix_ns: media_modified_unix_ns(movie),
        language: language
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_string()),
        evidence_floor_bits: evidence_floor.to_bits(),
        audio_track: if origin == "stt" { audio_track } else { None },
    };
    let meta_path = cache_meta_path(path);
    let bytes = match serde_json::to_vec_pretty(&meta) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(
                error = %error,
                cache = %path.display(),
                "cannot encode dialogue cue cache metadata"
            );
            return;
        }
    };
    if let Err(error) = std::fs::write(&meta_path, bytes) {
        tracing::warn!(
            error = %error,
            cache = %path.display(),
            "cannot write dialogue cue cache metadata"
        );
    }
}

pub(super) fn cache_check(
    path: &Path,
    origin: &str,
    movie: &Path,
    media: Option<&InputIdentity>,
    language: Option<&str>,
    evidence_floor: f32,
    audio_track: Option<usize>,
) -> CacheCheck {
    if !super::cues::has_cues(path) {
        return CacheCheck::NoCues;
    }
    let bytes = match std::fs::read(cache_meta_path(path)) {
        Ok(bytes) => bytes,
        Err(_) => return CacheCheck::MissingMetadata,
    };
    let meta: CueCacheMeta = match serde_json::from_slice(&bytes) {
        Ok(meta) => meta,
        Err(_) => return CacheCheck::UnreadableMetadata,
    };
    let Some(media) = media else {
        return CacheCheck::NoMedia;
    };
    if meta.schema_version != CUE_CACHE_SCHEMA_VERSION || meta.origin != origin {
        return CacheCheck::StaleMetadata;
    }
    if origin == "stt" {
        let language = language
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_string());
        if meta.language != language
            || meta.evidence_floor_bits != evidence_floor.to_bits()
            || meta.audio_track != audio_track
        {
            return CacheCheck::SettingsMismatch;
        }
    }
    if !meta.media.matches_metadata(media)
        || meta.media_modified_unix_ns != media_modified_unix_ns(movie)
    {
        return CacheCheck::MediaChanged;
    }
    if media.content_digest.is_some() {
        match &meta.media.content_digest {
            None => return CacheCheck::MetadataOnly,
            Some(recorded) if Some(recorded) != media.content_digest.as_ref() => {
                return CacheCheck::ContentChanged;
            }
            Some(_) => {}
        }
    }
    CacheCheck::Hit
}
