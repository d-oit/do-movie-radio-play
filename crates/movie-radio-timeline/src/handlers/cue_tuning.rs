//! Derived dialogue-cue tuning shared by `produce` and `radio-play`.

const ENV_PAD_MS: &str = "MRPLAY_DERIVED_CUE_PAD_MS";
const ENV_EVIDENCE_FLOOR: &str = "MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR";
const MAX_DERIVED_CUE_PAD_MS: u64 = 4_000;

/// Derived-cue tuning: pad applied around each speech-to-text cue when clipping
/// narration gaps, and the minimum Silero VAD evidence a derived cue must
/// carry. Both default to the shipped values so a run without overrides is
/// byte-identical to the pre-config era; `radio-play`/`produce` flags win over
/// the `MRPLAY_*` environment variables.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CueTuning {
    pub pad_ms: u64,
    pub evidence_floor: f32,
}

impl Default for CueTuning {
    fn default() -> Self {
        Self {
            pad_ms: movie_radio_goap::DEFAULT_DERIVED_CUE_PAD_MS,
            evidence_floor: movie_radio_goap::DEFAULT_DERIVED_CUE_EVIDENCE_FLOOR,
        }
    }
}

pub(crate) fn resolve_cue_tuning(
    flag_pad_ms: Option<u64>,
    flag_evidence_floor: Option<f32>,
) -> anyhow::Result<CueTuning> {
    let defaults = CueTuning::default();
    let pad_ms = match flag_pad_ms {
        Some(v) => v,
        None => env_parse::<u64>(ENV_PAD_MS)?.unwrap_or(defaults.pad_ms),
    };
    if pad_ms > MAX_DERIVED_CUE_PAD_MS {
        anyhow::bail!("derived cue pad {pad_ms} ms is out of range 0..={MAX_DERIVED_CUE_PAD_MS}");
    }
    let evidence_floor = match flag_evidence_floor {
        Some(v) => v,
        None => env_parse::<f32>(ENV_EVIDENCE_FLOOR)?.unwrap_or(defaults.evidence_floor),
    };
    if !(0.0..=1.0).contains(&evidence_floor) {
        anyhow::bail!("derived cue evidence floor {evidence_floor} is out of range 0.0..=1.0");
    }
    Ok(CueTuning {
        pad_ms,
        evidence_floor,
    })
}

fn env_parse<T>(name: &str) -> anyhow::Result<Option<T>>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    std::env::var(name)
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .map(|raw| {
            raw.parse::<T>()
                .map_err(|e| anyhow::anyhow!("{name}: not a valid value: {e}"))
        })
        .transpose()
}
