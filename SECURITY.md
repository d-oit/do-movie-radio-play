# Security Policy

## Reporting Security Vulnerabilities

If you discover a security vulnerability within `do-movie-radio-play`, please report it responsibly rather than opening a public issue.

Send vulnerability details and reproduction steps to the project security maintainers or open a draft security advisory via GitHub Security Advisories.

---

## Supply Chain Integrity & Release Attestation

Release artifacts published to GitHub Releases undergo automated build provenance attestation, SBOM generation, checksum generation, and fail-closed verification before publication.

### Covered Release Artifacts

The following release assets are generated during automated release workflow execution. Only the two archive tarballs are signed attestation subjects; the SBOM and the checksum manifest are checksummed files, not separate attestation subjects.

- `movie-radio-timeline-v<VERSION>-x86_64-unknown-linux-gnu.tar.gz`: Pre-compiled release binary archive for Linux `x86_64`. **Signed subject** (build provenance and CycloneDX SBOM attestations).
- `schemas-v<VERSION>.tar.gz`: Consolidated JSON Schema definitions. **Signed subject** (build provenance and CycloneDX SBOM attestations).
- `sbom-v<VERSION>.cdx.json`: CycloneDX JSON Software Bill of Materials (SBOM) for the Rust dependency graph derived from resolved locked dependencies (`Cargo.lock`). **Checksummed only**, not a separate attestation subject; its exact JSON is embedded as the predicate of the SBOM attestations on both tarballs.
- `SHA256SUMS`: Manifest containing SHA-256 cryptographic hashes for both archives and the SBOM file. **Checksummed manifest** (not itself listed inside `SHA256SUMS`, and not an attestation subject).

> **Target & Platform Scope**: Automated release archives are built for `x86_64-unknown-linux-gnu`. Source builds on other architectures or OS platforms should be compiled locally using `cargo build --release`.

---

## Software Bill of Materials (SBOM)

The SBOM (`sbom-v<VERSION>.cdx.json`) is generated directly from the locked Rust dependency graph (`Cargo.lock`) using `cargo-cyclonedx`, with the `movie-radio-timeline` crate as the root of the dependency graph.

- **Purpose & Scope**: The SBOM provides dependency inventory and incident-response evidence for security vulnerability scanning and dependency tracking. **Both release tarballs are bound to the same release-level Rust inventory**: the SBOM describes the `movie-radio-timeline` crate's dependency graph, **not** the contents or dependencies of the JSON-only schema bundle (`schemas-v<VERSION>.tar.gz`).
- **Security Boundary**: Publishing an SBOM does not prevent malicious upstream dependency publication; it establishes transparency and enables rapid vulnerability identification when CVEs are disclosed in third-party crates.

---

## Consumer Verification Instructions

Consumers downloading release archives from GitHub Releases can verify both artifact integrity and supply chain provenance.

### Prerequisites

- Bash and GNU coreutils (`sha256sum`)
- `jq`
- The GitHub CLI (`gh`), authenticated (`gh auth login`) with access to this repository's attestations

### 1. Verify Cryptographic Checksums

Run from the directory containing both tarballs, the SBOM and `SHA256SUMS`:

```bash
sha256sum -c SHA256SUMS
```

> **Note on Checksums vs. Signed Provenance**: A checksum file alone detects accidental corruption if the reference checksum is trusted. However, it does not prove which workflow, repository, tag, or commit produced the archive. Signed GitHub Artifact Attestations establish cryptographic proof of source commit and workflow identity.

### 2. Verify Signed Build Provenance and SBOM Attestations

From the same directory containing `movie-radio-timeline-*.tar.gz`, `schemas-*.tar.gz`, `sbom-*.cdx.json` and `SHA256SUMS`, run the verifier from a checkout of this repository:

```bash
bash /path/to/checkout/scripts/verify-release-attestations.sh d-oit/do-movie-radio-play
```

The verifier checks, for each of the two archive tarballs, both attestation predicate types explicitly with the GitHub CLI:

```bash
# Build provenance (SLSA provenance v1)
gh attestation verify movie-radio-timeline-v1.0.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo d-oit/do-movie-radio-play \
  --predicate-type https://slsa.dev/provenance/v1 \
  --format json

# CycloneDX SBOM
gh attestation verify movie-radio-timeline-v1.0.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo d-oit/do-movie-radio-play \
  --predicate-type https://cyclonedx.org/bom \
  --format json
```

A successful provenance command alone is **insufficient**: it proves the archive came from this repository's workflow, but it does not prove that the release's CycloneDX SBOM attestation exists for that exact archive, nor that the published SBOM file is the one that was attested. Checking only `--predicate-type https://slsa.dev/provenance/v1` would pass even when no SBOM was attested or when the attestation was never issued for the second archive.

The verifier therefore also performs a structural comparison on the verified CLI output: for each archive it requires a single verified statement whose `predicateType` is exactly `https://cyclonedx.org/bom`, whose `subject` entry matches both the archive's basename and its locally computed SHA-256 digest, and whose `predicate` is structurally equal to the downloaded `sbom-*.cdx.json` document (object key order and whitespace are ignored; array order and values, including nested component versions, must match). It evaluates only the `verificationResult.statement` objects emitted by `gh attestation verify` after successful verification; it ignores the raw bundle, the release checksum manifest, and substring matches in raw output, and it fails closed if either predicate is missing for either archive.

`--repo` restricts the lookup to attestations for the named repository; it does not by itself enforce a particular ref or commit policy beyond what GitHub's attestation verification checks.

Successful verification confirms that:
1. Both archive tarballs have verified build provenance and CycloneDX SBOM attestations for the authentic source repository (`d-oit/do-movie-radio-play`).
2. Each verified attestation statement binds the exact archive basename and SHA-256 digest of the local download.
3. The attested CycloneDX predicate is structurally identical to the downloaded `sbom-v<VERSION>.cdx.json`.
