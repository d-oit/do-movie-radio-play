//! Resolve the opt-in vocal-separation veto policy from CLI flag or env.

use anyhow::Result;
use movie_radio_types::SeparationPolicy;

const ENV_SEPARATION_POLICY: &str = "MRPLAY_SEPARATION_POLICY";

/// CLI flag beats `MRPLAY_SEPARATION_POLICY`; both default to `binary`.
pub(crate) fn resolve_separation_policy(flag: Option<&str>) -> Result<SeparationPolicy> {
    let raw = match flag {
        Some(value) => Some(value.to_string()),
        None => std::env::var(ENV_SEPARATION_POLICY).ok(),
    };
    match raw
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => SeparationPolicy::parse(value),
        None => Ok(SeparationPolicy::Binary),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn defaults_to_binary_and_parses_flags() -> Result<()> {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var(ENV_SEPARATION_POLICY);
        assert_eq!(resolve_separation_policy(None)?, SeparationPolicy::Binary);
        assert_eq!(
            resolve_separation_policy(Some("calibrated"))?,
            SeparationPolicy::Calibrated
        );
        assert!(resolve_separation_policy(Some("nope")).is_err());
        Ok(())
    }

    #[test]
    fn env_is_used_when_flag_is_absent() -> Result<()> {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var(ENV_SEPARATION_POLICY, "calibrated");
        assert_eq!(
            resolve_separation_policy(None)?,
            SeparationPolicy::Calibrated
        );
        assert_eq!(
            resolve_separation_policy(Some("binary"))?,
            SeparationPolicy::Binary
        );
        std::env::remove_var(ENV_SEPARATION_POLICY);
        Ok(())
    }

    #[test]
    fn empty_env_falls_back_to_binary() -> Result<()> {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var(ENV_SEPARATION_POLICY, "   ");
        assert_eq!(resolve_separation_policy(None)?, SeparationPolicy::Binary);
        std::env::remove_var(ENV_SEPARATION_POLICY);
        Ok(())
    }
}
