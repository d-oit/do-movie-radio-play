#!/usr/bin/env bash
# Verifies release build provenance and CycloneDX SBOM attestations for the
# downloaded release artifacts. Intended to run from the directory containing
# the two release archives, the SBOM, and SHA256SUMS.
#
# Usage: verify-release-attestations.sh OWNER/REPO
set -euo pipefail
shopt -s nullglob

readonly PROVENANCE_URI="https://slsa.dev/provenance/v1"
readonly SBOM_URI="https://cyclonedx.org/bom"

usage() {
  echo "Usage: $0 OWNER/REPO" >&2
}

if [[ $# -ne 1 || -z "$1" || -z "${1//[[:space:]]/}" ]]; then
  usage
  exit 2
fi
readonly repo="$1"

# Prints the single regular file matching the pattern, or fails with a
# diagnostic naming the pattern when the match is missing or ambiguous.
select_one() {
  local pattern="$1"
  local matches=()
  local match

  for match in $pattern; do
    if [[ -f "$match" && -r "$match" ]]; then
      matches+=("$match")
    elif [[ -e "$match" ]]; then
      echo "$pattern: matched unreadable or non-regular entry: $match" >&2
      return 1
    fi
  done

  if [[ ${#matches[@]} -eq 0 ]]; then
    echo "$pattern: required release artifact not found" >&2
    return 1
  fi
  if [[ ${#matches[@]} -gt 1 ]]; then
    echo "$pattern: expected exactly one regular file, found ${#matches[@]}: ${matches[*]}" >&2
    return 1
  fi

  printf '%s\n' "${matches[0]}"
}

# Validates that the SBOM is exactly one JSON object with bomFormat CycloneDX.
validate_sbom() {
  local sbom_file="$1"
  local summary

  if ! summary="$(jq -s -r '
    if length != 1 then
      "expected exactly one JSON document, got \(length)"
    elif (.[0] | type) != "object" then
      "expected a JSON object, got \(.[0] | type)"
    elif .[0].bomFormat != "CycloneDX" then
      "expected bomFormat CycloneDX, got \(.[0].bomFormat // "null" | tojson)"
    else
      "ok"
    end
  ' "$sbom_file" 2>&1)"; then
    echo "$sbom_file: invalid JSON: ${summary}" >&2
    return 1
  fi
  if [[ "$summary" != "ok" ]]; then
    echo "$sbom_file: invalid SBOM: ${summary}" >&2
    return 1
  fi
}

# Fails unless the streamed `gh attestation verify --format json` response has
# a single entry whose statement binds the archive basename and SHA-256 digest
# under the requested predicate type, and (for CycloneDX) the exact SBOM
# object as predicate on that same statement.
verify_attestation() {
  local archive="$1"
  local digest="$2"
  local predicate_type="$3"
  local sbom_file="$4"
  local name
  name="$(basename "$archive")"

  if ! gh attestation verify "$archive" \
    --repo "$repo" \
    --predicate-type "$predicate_type" \
    --format json |
    jq -e -s \
      --arg name "$name" \
      --arg digest "$digest" \
      --arg uri "$predicate_type" \
      --slurpfile sbom "$sbom_file" '
      length == 1
      and (.[0] | type == "array")
      and any(.[0][];
        try (
          type == "object"
          and (.verificationResult.statement | type == "object")
          and .verificationResult.statement.predicateType == $uri
          and any(.verificationResult.statement.subject[]?;
                type == "object"
                and .name == $name
                and .digest.sha256 == $digest)
          and (if $uri == "https://cyclonedx.org/bom"
               then .verificationResult.statement.predicate == $sbom[0]
               else true
               end)
        ) catch false
      )
    ' >/dev/null; then
    return 1
  fi
}

# 1. Resolve exactly one regular file for every published pattern.
if ! timeline_archive="$(select_one 'movie-radio-timeline-*.tar.gz')"; then
  exit 1
fi
if ! schemas_archive="$(select_one 'schemas-*.tar.gz')"; then
  exit 1
fi
if ! sbom_file="$(select_one 'sbom-*.cdx.json')"; then
  exit 1
fi

# 2. Validate the SBOM before using it as a predicate.
if ! validate_sbom "$sbom_file"; then
  exit 1
fi

# 3. Compute each archive digest once, then verify both predicates.
for archive in "$timeline_archive" "$schemas_archive"; do
  if ! checksum="$(sha256sum -- "$archive")"; then
    echo "$archive: unreadable archive" >&2
    exit 1
  fi
  digest="${checksum%% *}"
  if [[ ! "$digest" =~ ^[0-9a-f]{64}$ ]]; then
    echo "$archive: could not compute SHA-256 digest" >&2
    exit 1
  fi

  if ! verify_attestation "$archive" "$digest" "$PROVENANCE_URI" "$sbom_file"; then
    echo "$archive: provenance verification failed" >&2
    exit 1
  fi

  if ! verify_attestation "$archive" "$digest" "$SBOM_URI" "$sbom_file"; then
    echo "$archive: CycloneDX verification failed (expected $sbom_file)" >&2
    exit 1
  fi

  echo "$archive: provenance and CycloneDX attestations verified"
done
