#!/usr/bin/env bash
# Exercises scripts/verify-release-attestations.sh against a stub gh so the
# fail-closed verification logic is covered offline with real jq and sha256sum.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly verifier="${script_dir}/verify-release-attestations.sh"
readonly repo="d-oit/do-movie-radio-play"
# Predicate URIs and the payload shape were confirmed with the attest-sbom
# predicate entrypoint at commit 534423496eab34674190bc45fdacbb8b1198e07f
# (dist/index.js git blob a405c60a5e328af582ac31666e72839d66a522b5): it emits
# predicate-type https://cyclonedx.org/bom and the full SBOM JSON object as
# the predicate. Tests use frozen fixture data and never call the network.
readonly slsa_uri="https://slsa.dev/provenance/v1"
readonly cdx_uri="https://cyclonedx.org/bom"
readonly timeline_name="movie-radio-timeline-v0.1.0-x86_64-unknown-linux-gnu.tar.gz"
readonly schemas_name="schemas-v0.1.0.tar.gz"
readonly sbom_name="sbom-v0.1.0.cdx.json"

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

readonly bin_dir="${tmp}/bin"
readonly fixture_dir="${tmp}/fixture"
readonly work="${tmp}/work"
readonly responses="${tmp}/responses"
readonly gh_log="${tmp}/gh.log"
readonly out_file="${tmp}/stdout"
readonly err_file="${tmp}/stderr"

mkdir -p "${bin_dir}" "${fixture_dir}"

# Stub gh: verifies the CLI invocation shape (subcommand, file existence,
# --repo, --predicate-type, --format json) and returns the configured response
# for that file and predicate type, or exits with the configured status.
cat >"${bin_dir}/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail

if [[ "${1:-}" != "attestation" || "${2:-}" != "verify" ]]; then
  echo "stub gh: unexpected command: $*" >&2
  exit 98
fi
shift 2

file="${1:-}"
shift || true
if [[ ! -f "${file}" ]]; then
  echo "stub gh: unexpected file: ${file}" >&2
  exit 98
fi

repo=""
predicate=""
format=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --repo)
      repo="${2:-}"
      shift 2
      ;;
    --predicate-type)
      predicate="${2:-}"
      shift 2
      ;;
    --format)
      format="${2:-}"
      shift 2
      ;;
    *)
      echo "stub gh: unexpected argument: $1" >&2
      exit 98
      ;;
  esac
done

if [[ "${repo}" != "${GH_EXPECT_REPO:-}" ]]; then
  echo "stub gh: unexpected repo: ${repo}" >&2
  exit 98
fi
if [[ "${format}" != "json" ]]; then
  echo "stub gh: unexpected format: ${format}" >&2
  exit 98
fi

case "${predicate}" in
  "https://slsa.dev/provenance/v1") key="slsa" ;;
  "https://cyclonedx.org/bom") key="cdx" ;;
  *)
    echo "stub gh: unexpected predicate type: ${predicate}" >&2
    exit 98
    ;;
esac

base="$(basename "${file}")"
printf 'verify file=%s repo=%s predicate=%s format=%s\n' \
  "${file}" "${repo}" "${predicate}" "${format}" >>"${GH_LOG}"

resp="${GH_RESPONSES}/${base}__${key}.json"
status_file="${GH_RESPONSES}/${base}__${key}.status"
stderr_file="${GH_RESPONSES}/${base}__${key}.stderr"

if [[ -f "${stderr_file}" ]]; then
  cat "${stderr_file}" >&2
fi
if [[ -f "${resp}" ]]; then
  cat "${resp}"
fi
if [[ -f "${status_file}" ]]; then
  exit "$(cat "${status_file}")"
fi
if [[ ! -f "${resp}" ]]; then
  echo "stub gh: no response configured for ${base} (${key})" >&2
  exit 99
fi
STUB
chmod +x "${bin_dir}/gh"

export PATH="${bin_dir}:${PATH}"
export GH_EXPECT_REPO="${repo}"
export GH_RESPONSES="${responses}"
export GH_LOG="${gh_log}"

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# Frozen byte fixtures: two distinct archives and a compact CycloneDX SBOM
# with a nested component whose version is compared structurally.
{
  printf '%s\n' 'timeline-archive-fixture-bytes'
} >"${fixture_dir}/${timeline_name}"
{
  printf '%s\n' 'schemas-archive-fixture-bytes'
} >"${fixture_dir}/${schemas_name}"
cat >"${fixture_dir}/${sbom_name}" <<'JSON'
{"bomFormat":"CycloneDX","specVersion":"1.4","serialNumber":"urn:uuid:11111111-1111-4111-8111-111111111111","version":1,"components":[{"type":"library","name":"outer","version":"1","components":[{"type":"library","name":"inner","version":"1.2.3"}]}]}
JSON
(
  cd "${fixture_dir}" &&
    sha256sum "${timeline_name}" "${schemas_name}" "${sbom_name}" >SHA256SUMS
)
timeline_digest="$(sha256sum "${fixture_dir}/${timeline_name}" | awk '{print $1}')"
schemas_digest="$(sha256sum "${fixture_dir}/${schemas_name}" | awk '{print $1}')"
readonly timeline_digest schemas_digest
readonly wrong_digest="0000000000000000000000000000000000000000000000000000000000000000"

reset_case() {
  rm -rf "${work}" "${responses}"
  mkdir -p "${work}" "${responses}"
  cp "${fixture_dir}/${timeline_name}" "${fixture_dir}/${schemas_name}" \
    "${fixture_dir}/${sbom_name}" "${fixture_dir}/SHA256SUMS" "${work}/"
  : >"${gh_log}"
}

# Builds one CLI-shaped response array. Each entry is passed as a statement
# object (predicateType, subject, optional predicate) and wrapped in the
# verificationResult envelope.
write_response() {
  local name="$1" key="$2"
  shift 2
  printf '%s\n' "$@" | jq -s '[.[] | {verificationResult:{statement:.}}]' \
    >"${responses}/${name}__${key}.json"
}

statement() {
  local uri="$1" subject_json="$2" predicate_json="${3:-}"
  if [[ -n "${predicate_json}" ]]; then
    jq -n -c --arg uri "${uri}" --argjson subject "${subject_json}" \
      --slurpfile predicate "${predicate_json}" \
      '{predicateType:$uri,subject:$subject,predicate:$predicate[0]}'
  else
    jq -n -c --arg uri "${uri}" --argjson subject "${subject_json}" \
      '{predicateType:$uri,subject:$subject}'
  fi
}

subject() {
  jq -n -c --arg name "$1" --arg digest "$2" \
    '[{name:$name,digest:{sha256:$digest}}]'
}

write_good() {
  local t_subject s_subject
  t_subject="$(subject "${timeline_name}" "${timeline_digest}")"
  s_subject="$(subject "${schemas_name}" "${schemas_digest}")"
  write_response "${timeline_name}" slsa \
    "$(statement "${slsa_uri}" "${t_subject}")"
  write_response "${timeline_name}" cdx \
    "$(statement "${cdx_uri}" "${t_subject}" "${work}/${sbom_name}")"
  write_response "${schemas_name}" slsa \
    "$(statement "${slsa_uri}" "${s_subject}")"
  write_response "${schemas_name}" cdx \
    "$(statement "${cdx_uri}" "${s_subject}" "${work}/${sbom_name}")"
}

run_case() {
  local expected="$1" label="$2"
  shift 2
  local status
  set +e
  (cd "${work}" && bash "${verifier}" "$@") >"${out_file}" 2>"${err_file}"
  status=$?
  set -e
  if [[ ${status} -ne ${expected} ]]; then
    fail "${label}: expected exit ${expected}, got ${status}; stderr: $(cat "${err_file}")"
  fi
}

assert_stderr() {
  local label="$1" expected="$2"
  grep -Fq -- "${expected}" "${err_file}" ||
    fail "${label}: stderr missing '${expected}': $(cat "${err_file}")"
}

assert_stdout() {
  local label="$1" expected="$2"
  grep -Fq -- "${expected}" "${out_file}" ||
    fail "${label}: stdout missing '${expected}': $(cat "${out_file}")"
}

assert_call_count() {
  local label="$1" expected="$2" actual
  actual="$(wc -l <"${gh_log}")"
  [[ ${actual} -eq ${expected} ]] ||
    fail "${label}: expected ${expected} gh calls, got ${actual}: $(cat "${gh_log}")"
}

assert_call() {
  local label="$1" index="$2" expected="$3" actual
  actual="$(sed -n "$((index + 1))p" "${gh_log}")"
  [[ "${actual}" == "${expected}" ]] ||
    fail "${label}: gh call ${index} was '${actual}', expected '${expected}'"
}

# ---------------------------------------------------------------------------
# Usage errors
# ---------------------------------------------------------------------------
reset_case
write_good
run_case 2 "no arguments"
assert_stderr "no arguments" "Usage:"
run_case 2 "empty repository argument" ""
assert_stderr "empty repository argument" "Usage:"
run_case 2 "whitespace repository argument" "   "
assert_stderr "whitespace repository argument" "Usage:"
run_case 2 "too many arguments" "${repo}" extra
assert_stderr "too many arguments" "Usage:"
assert_call_count "usage errors must not call gh" 0

# ---------------------------------------------------------------------------
# Baseline: both predicate types for both archives, exact CLI arguments
# ---------------------------------------------------------------------------
run_case 0 "all attestations valid" "${repo}"
assert_call_count "all attestations valid" 4
assert_call "all attestations valid" 0 \
  "verify file=${timeline_name} repo=${repo} predicate=${slsa_uri} format=json"
assert_call "all attestations valid" 1 \
  "verify file=${timeline_name} repo=${repo} predicate=${cdx_uri} format=json"
assert_call "all attestations valid" 2 \
  "verify file=${schemas_name} repo=${repo} predicate=${slsa_uri} format=json"
assert_call "all attestations valid" 3 \
  "verify file=${schemas_name} repo=${repo} predicate=${cdx_uri} format=json"
assert_stdout "all attestations valid" "${timeline_name}"
assert_stdout "all attestations valid" "${schemas_name}"

# ---------------------------------------------------------------------------
# Reordered SBOM keys, different formatting, multi-subject statements and
# matching entries later in the result array all verify
# ---------------------------------------------------------------------------
reset_case
jq --indent 4 'walk(if type == "object" then to_entries | reverse | from_entries else . end)' \
  "${fixture_dir}/${sbom_name}" >"${tmp}/reordered-sbom.json"
t_multi="$(subject "decoy" "${wrong_digest}" | jq -c --arg n "${timeline_name}" --arg d "${timeline_digest}" '. + [{name:$n,digest:{sha256:$d}}]')"
s_multi="$(subject "decoy" "${wrong_digest}" | jq -c --arg n "${schemas_name}" --arg d "${schemas_digest}" '. + [{name:$n,digest:{sha256:$d}}]')"
t_wrong_only="$(subject "decoy" "${wrong_digest}")"
t_subject="$(subject "${timeline_name}" "${timeline_digest}")"
s_subject="$(subject "${schemas_name}" "${schemas_digest}")"
# First CycloneDX entries carry the right subject but a different predicate, so
# only the later matching statement can satisfy the check.
jq '.components[0].components[0].version = "6.6.6"' \
  "${fixture_dir}/${sbom_name}" >"${tmp}/stale-sbom.json"
write_response "${timeline_name}" slsa \
  "$(statement "${slsa_uri}" "${t_wrong_only}")" \
  "$(statement "${slsa_uri}" "${t_multi}")"
write_response "${timeline_name}" cdx \
  "$(statement "${cdx_uri}" "${t_subject}" "${tmp}/stale-sbom.json")" \
  "$(statement "${cdx_uri}" "${t_multi}" "${tmp}/reordered-sbom.json")"
write_response "${schemas_name}" slsa \
  "$(statement "${slsa_uri}" "${s_multi}")"
write_response "${schemas_name}" cdx \
  "$(statement "${cdx_uri}" "${s_subject}" "${tmp}/stale-sbom.json")" \
  "$(statement "${cdx_uri}" "${s_multi}" "${tmp}/reordered-sbom.json")"
run_case 0 "reordered SBOM and later matches" "${repo}"

# ---------------------------------------------------------------------------
# Missing provenance on the first archive
# ---------------------------------------------------------------------------
reset_case
write_good
rm "${responses}/${timeline_name}__slsa.json"
printf '0\n' >"${responses}/${timeline_name}__slsa.status"
printf 'Error: no attestations found\n' >"${responses}/${timeline_name}__slsa.stderr"
run_case 1 "missing provenance on first archive" "${repo}"
assert_stderr "missing provenance on first archive" \
  "${timeline_name}: provenance verification failed"

# ---------------------------------------------------------------------------
# Missing provenance on the second archive alone
# ---------------------------------------------------------------------------
reset_case
write_good
rm "${responses}/${schemas_name}__slsa.json"
printf '0\n' >"${responses}/${schemas_name}__slsa.status"
run_case 1 "missing provenance on second archive" "${repo}"
assert_stderr "missing provenance on second archive" \
  "${schemas_name}: provenance verification failed"

# ---------------------------------------------------------------------------
# Valid provenance but absent CycloneDX: nonzero gh, [] and only SLSA returned
# ---------------------------------------------------------------------------
reset_case
write_good
rm "${responses}/${timeline_name}__cdx.json"
printf '1\n' >"${responses}/${timeline_name}__cdx.status"
run_case 1 "missing CycloneDX nonzero gh" "${repo}"
assert_stderr "missing CycloneDX nonzero gh" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

reset_case
write_good
printf '[]\n' >"${responses}/${timeline_name}__cdx.json"
run_case 1 "missing CycloneDX empty array" "${repo}"
assert_stderr "missing CycloneDX empty array" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

reset_case
write_good
cp "${responses}/${timeline_name}__slsa.json" "${responses}/${timeline_name}__cdx.json"
run_case 1 "only SLSA statement returned for CycloneDX" "${repo}"
assert_stderr "only SLSA statement returned for CycloneDX" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Missing CycloneDX on the second archive alone
# ---------------------------------------------------------------------------
reset_case
write_good
printf '1\n' >"${responses}/${schemas_name}__cdx.status"
rm "${responses}/${schemas_name}__cdx.json"
run_case 1 "missing CycloneDX on second archive" "${repo}"
assert_stderr "missing CycloneDX on second archive" \
  "${schemas_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Incorrect digest
# ---------------------------------------------------------------------------
reset_case
write_good
t_slsa="$(subject "${timeline_name}" "${wrong_digest}")"
write_response "${timeline_name}" slsa "$(statement "${slsa_uri}" "${t_slsa}")"
run_case 1 "wrong digest in provenance" "${repo}"
assert_stderr "wrong digest in provenance" \
  "${timeline_name}: provenance verification failed"

reset_case
write_good
s_cdx="$(subject "${schemas_name}" "${wrong_digest}")"
write_response "${schemas_name}" cdx \
  "$(statement "${cdx_uri}" "${s_cdx}" "${work}/${sbom_name}")"
run_case 1 "wrong digest in CycloneDX" "${repo}"
assert_stderr "wrong digest in CycloneDX" \
  "${schemas_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Wrong subject name
# ---------------------------------------------------------------------------
reset_case
write_good
wrong_name_subject="$(subject "movie-radio-timeline-v0.1.0-wrong.tar.gz" "${timeline_digest}")"
write_response "${timeline_name}" slsa \
  "$(statement "${slsa_uri}" "${wrong_name_subject}")"
run_case 1 "wrong subject name" "${repo}"
assert_stderr "wrong subject name" \
  "${timeline_name}: provenance verification failed"

# ---------------------------------------------------------------------------
# Name and digest match only on separate subjects of the same statement
# ---------------------------------------------------------------------------
split_subject="$(jq -n -c \
  --arg n "${timeline_name}" \
  --arg d "${timeline_digest}" \
  --arg w "${wrong_digest}" \
  '[{name:$n,digest:{sha256:$w}},{name:"decoy",digest:{sha256:$d}}]')"
reset_case
write_good
write_response "${timeline_name}" slsa \
  "$(statement "${slsa_uri}" "${split_subject}")"
run_case 1 "partial subject match in provenance" "${repo}"
assert_stderr "partial subject match in provenance" \
  "${timeline_name}: provenance verification failed"

reset_case
write_good
write_response "${timeline_name}" cdx \
  "$(statement "${cdx_uri}" "${split_subject}" "${work}/${sbom_name}")"
run_case 1 "partial subject match in CycloneDX" "${repo}"
assert_stderr "partial subject match in CycloneDX" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Matching digest and matching inventory on separate statements
# ---------------------------------------------------------------------------
reset_case
write_good
digest_statement="$(statement "${cdx_uri}" "$(subject "${timeline_name}" "${timeline_digest}")")"
inventory_statement="$(statement "${cdx_uri}" "$(subject "decoy" "${wrong_digest}")" "${work}/${sbom_name}")"
write_response "${timeline_name}" cdx "${digest_statement}" "${inventory_statement}"
run_case 1 "digest and inventory on separate statements" "${repo}"
assert_stderr "digest and inventory on separate statements" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Substituted nested component version
# ---------------------------------------------------------------------------
reset_case
write_good
jq '.components[0].components[0].version = "6.6.6"' \
  "${fixture_dir}/${sbom_name}" >"${tmp}/tampered-sbom-for-response.json"
write_response "${timeline_name}" cdx \
  "$(statement "${cdx_uri}" "$(subject "${timeline_name}" "${timeline_digest}")" "${tmp}/tampered-sbom-for-response.json")"
run_case 1 "substituted nested component version" "${repo}"
assert_stderr "substituted nested component version" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Substituted download with regenerated SHA256SUMS: checksums still pass,
# verifier rejects
# ---------------------------------------------------------------------------
reset_case
write_good
{
  printf '%s\n' 'tampered-timeline-archive-bytes'
} >"${work}/${timeline_name}"
(
  cd "${work}" &&
    sha256sum "${timeline_name}" "${schemas_name}" "${sbom_name}" >SHA256SUMS
)
set +e
(cd "${work}" && sha256sum -c SHA256SUMS) >"${out_file}" 2>"${err_file}"
checksum_status=$?
set -e
[[ ${checksum_status} -eq 0 ]] ||
  fail "regenerated SHA256SUMS should still verify, got ${checksum_status}: $(cat "${err_file}")"
run_case 1 "substituted download rejected by verifier" "${repo}"
assert_stderr "substituted download rejected by verifier" \
  "${timeline_name}: provenance verification failed"

# ---------------------------------------------------------------------------
# Substituted downloaded SBOM with regenerated SHA256SUMS: checksums still
# pass, verifier rejects because the attested predicate no longer matches
# ---------------------------------------------------------------------------
reset_case
write_good
jq '.components[0].components[0].version = "6.6.6"' \
  "${fixture_dir}/${sbom_name}" >"${work}/${sbom_name}"
(
  cd "${work}" &&
    sha256sum "${timeline_name}" "${schemas_name}" "${sbom_name}" >SHA256SUMS
)
set +e
(cd "${work}" && sha256sum -c SHA256SUMS) >"${out_file}" 2>"${err_file}"
checksum_status=$?
set -e
[[ ${checksum_status} -eq 0 ]] ||
  fail "regenerated SHA256SUMS should still verify, got ${checksum_status}: $(cat "${err_file}")"
run_case 1 "substituted SBOM rejected by verifier" "${repo}"
assert_stderr "substituted SBOM rejected by verifier" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Unreadable inputs (skipped when running as root, which can read 000 files)
# ---------------------------------------------------------------------------
reset_case
write_good
chmod 000 "${work}/${sbom_name}"
if [[ ! -r "${work}/${sbom_name}" ]]; then
  run_case 1 "unreadable SBOM" "${repo}"
  assert_stderr "unreadable SBOM" "${sbom_name}"
  assert_call_count "unreadable SBOM must not call gh" 0
fi
chmod 644 "${work}/${sbom_name}"

reset_case
write_good
chmod 000 "${work}/${timeline_name}"
if [[ ! -r "${work}/${timeline_name}" ]]; then
  run_case 1 "unreadable archive" "${repo}"
  assert_stderr "unreadable archive" "${timeline_name}"
  assert_call_count "unreadable archive must not call gh" 0
fi
chmod 644 "${work}/${timeline_name}"

# ---------------------------------------------------------------------------
# Non-regular entry matching a published pattern
# ---------------------------------------------------------------------------
reset_case
write_good
rm "${work}/${sbom_name}"
mkdir "${work}/${sbom_name}"
run_case 1 "non-regular SBOM entry" "${repo}"
assert_stderr "non-regular SBOM entry" "${sbom_name}"
assert_call_count "non-regular SBOM entry must not call gh" 0

# ---------------------------------------------------------------------------
# Malformed responses
# ---------------------------------------------------------------------------
reset_case
write_good
printf 'not json\n' >"${responses}/${timeline_name}__slsa.json"
run_case 1 "malformed JSON response" "${repo}"
assert_stderr "malformed JSON response" \
  "${timeline_name}: provenance verification failed"

reset_case
write_good
printf '[]\n[]\n' >"${responses}/${schemas_name}__slsa.json"
run_case 1 "multiple top-level responses" "${repo}"
assert_stderr "multiple top-level responses" \
  "${schemas_name}: provenance verification failed"

reset_case
write_good
printf '{}\n' >"${responses}/${schemas_name}__cdx.json"
run_case 1 "non-array response" "${repo}"
assert_stderr "non-array response" \
  "${schemas_name}: CycloneDX verification failed (expected ${sbom_name})"

reset_case
write_good
jq -n '[{verificationResult:{statement:{predicateType:"https://slsa.dev/provenance/v1",subject:[{name:"x",digest:{sha256:"y"}}]}}}]' \
  >"${responses}/${timeline_name}__cdx.json"
run_case 1 "wrong predicate type in response" "${repo}"
assert_stderr "wrong predicate type in response" \
  "${timeline_name}: CycloneDX verification failed (expected ${sbom_name})"

# ---------------------------------------------------------------------------
# Missing or ambiguous inputs
# ---------------------------------------------------------------------------
reset_case
write_good
rm "${work}/${schemas_name}"
run_case 1 "missing schemas archive" "${repo}"
assert_stderr "missing schemas archive" "schemas-*.tar.gz"
assert_call_count "missing schemas archive must not call gh" 0

reset_case
write_good
cp "${work}/${timeline_name}" "${work}/movie-radio-timeline-v9.9.9-x86_64-unknown-linux-gnu.tar.gz"
run_case 1 "ambiguous timeline archives" "${repo}"
assert_stderr "ambiguous timeline archives" "movie-radio-timeline-*.tar.gz"

reset_case
write_good
cp "${work}/${schemas_name}" "${work}/schemas-v9.9.9.tar.gz"
run_case 1 "ambiguous schemas archives" "${repo}"
assert_stderr "ambiguous schemas archives" "schemas-*.tar.gz"

reset_case
write_good
rm "${work}/${sbom_name}"
run_case 1 "missing SBOM" "${repo}"
assert_stderr "missing SBOM" "sbom-*.cdx.json"
assert_call_count "missing SBOM must not call gh" 0

reset_case
write_good
cp "${work}/${sbom_name}" "${work}/sbom-v9.9.9.cdx.json"
run_case 1 "ambiguous SBOMs" "${repo}"
assert_stderr "ambiguous SBOMs" "sbom-*.cdx.json"

# ---------------------------------------------------------------------------
# Invalid SBOM contents
# ---------------------------------------------------------------------------
reset_case
write_good
printf '{"bomFormat":"SPDX"}\n' >"${work}/${sbom_name}"
run_case 1 "wrong bomFormat" "${repo}"
assert_stderr "wrong bomFormat" "${sbom_name}"
assert_call_count "wrong bomFormat must not call gh" 0

reset_case
write_good
printf '{"bomFormat":"CycloneDX"}\n{"bomFormat":"CycloneDX"}\n' \
  >"${work}/${sbom_name}"
run_case 1 "multiple JSON documents in SBOM" "${repo}"
assert_stderr "multiple JSON documents in SBOM" "${sbom_name}"
assert_call_count "multiple JSON documents in SBOM must not call gh" 0

reset_case
write_good
printf '[]\n' >"${work}/${sbom_name}"
run_case 1 "SBOM non-object" "${repo}"
assert_stderr "SBOM non-object" "${sbom_name}"
assert_call_count "SBOM non-object must not call gh" 0

reset_case
write_good
printf '{not json\n' >"${work}/${sbom_name}"
run_case 1 "SBOM malformed JSON" "${repo}"
assert_stderr "SBOM malformed JSON" "${sbom_name}"

echo "verify-release-attestations: all checks passed"
