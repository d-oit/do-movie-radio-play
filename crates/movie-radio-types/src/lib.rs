pub mod app_config;
pub mod compute;
pub mod config;
pub mod diarization;
pub mod error;
pub mod features;
pub mod fingerprint;
pub mod frame;
pub mod llm_policy;
pub mod metrics;
pub mod narrator_types;
pub mod provider_registry;
pub mod segment;
pub mod separation;
pub mod sfx_types;
pub mod validation;
pub mod voice_clone;
pub mod voice_types;

pub use app_config::{
    AppConfig, CharacterConfig, NarratorConfig, NarratorLlmConfig, NarratorOllamaConfig,
    NarratorOpenRouterConfig, OutputConfig, PipelineConfig, ProvidersConfig, VisualConfig,
    VoiceCloneConfig, VoiceCloneRoutingConfig, VoiceConfig,
};
pub use compute::{ComputeEndpoint, ExecutionLocation};
pub use config::{
    AnalysisConfig, AudioCppConfig, AudioCppLocalConfig, AudioCppRemoteConfig, ElevenLabsConfig,
    GpuPolicyConfig, GpuPoolEndpoint, KokoroConfig, MergeOptions, MergeStrategy, OrpheusConfig,
    Qwen3Config, VoiceProvidersConfig, VoiceSynthesisConfig,
};
pub use diarization::{DiarizationTrack, SpeakerAttribution, SpeakerTurn};
pub use error::TimelineError;
pub use features::FeatureSet;
pub use fingerprint::Fingerprint;
pub use frame::Frame;
pub use llm_policy::{check_endpoint, PolicyViolation, ALLOWED_PROVIDERS, FORBIDDEN_KEY_ENVS};
pub use metrics::{parse_peak_rss_kb, peak_rss_kb, BenchmarkResult, StageDurations};
pub use narrator_types::{parse_narrator_style, NarratorParams, NarratorStyle, RenderedPrompt};
pub use provider_registry::{ProviderEntry, ProviderRegistry};
pub use segment::{
    AiVoiceOutput, GapAnalysisOutput, GapTrend, Segment, SegmentKind, TimelineOutput, VisualGap,
};
pub use separation::{SeparationPolicy, SeparationTrack};
pub use sfx_types::{
    AiGenerateConfig, FreesoundConfig, LocalSfxConfig, MissingSfxPolicy, SfxAssetProvenance,
    SfxCandidate, SfxLicense, SfxProviderCapabilities, SfxQuery, SfxTransformation, SfxTrigger,
    SoundEffectsConfig,
};
pub use voice_clone::{VoiceReference, VoiceReferenceParams};
pub use voice_types::{
    AudioOutput, Emotion, ProviderCapabilities, SynthesisRequest, VoiceSynthesizer,
};
