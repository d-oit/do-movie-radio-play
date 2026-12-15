#!/usr/bin/env bash
# scripts/validate-agent-entrypoints.sh
# Validates that assistant-specific entrypoints follow the 3-layer model.
set -euo pipefail

# Root-level adapters
AGENT_FILES=("CLAUDE.md" "GEMINI.md" "QWEN.md")
# Subdirectory adapters
SUB_ADAPTERS=(".claude/rules.md" ".cursor/rules.md" ".gemini/rules.md" ".qwen/rules.md" ".opencode/rules/rust-rules.md")

EXPECTED_REF="@AGENTS.md"
EXIT_CODE=0

echo "Checking agent entrypoints..."

for file in "${AGENT_FILES[@]}" "${SUB_ADAPTERS[@]}"; do
    if [[ ! -f "$file" ]]; then
        echo "❌ Error: Required agent adapter '$file' is missing."
        EXIT_CODE=1
        continue
    fi

    # Check if file contains @AGENTS.md
    if grep -q "$EXPECTED_REF" "$file"; then
        echo "✅ $file follows the reference model (contains $EXPECTED_REF)."
    else
        echo "❌ Error: $file is not a valid agent adapter."
        echo "Expected file to contain: '$EXPECTED_REF'"
        EXIT_CODE=1
    fi

    # Check for the standard header
    if grep -q "Canonical project rules live in AGENTS.md" "$file"; then
        echo "✅ $file has the standard header."
    else
        echo "❌ Error: $file is missing the standard adapter header."
        EXIT_CODE=1
    fi
done

# Check AGENTS.md line count
AGENTS_LOC=$(wc -l < AGENTS.md)
MAX_LINES_AGENTS_MD=$(awk -F= '/^MAX_LINES_AGENTS_MD=[0-9]+$/ { print $2; exit }' AGENTS.md)
if [[ ! "$MAX_LINES_AGENTS_MD" =~ ^[0-9]+$ ]]; then
    echo "❌ Error: AGENTS.md is missing a numeric MAX_LINES_AGENTS_MD declaration."
    EXIT_CODE=1
elif [[ "$AGENTS_LOC" -le "$MAX_LINES_AGENTS_MD" ]]; then
    echo "✅ AGENTS.md length ($AGENTS_LOC) is within the $MAX_LINES_AGENTS_MD LOC limit."
else
    echo "❌ Error: AGENTS.md is too long ($AGENTS_LOC lines). Must be <= $MAX_LINES_AGENTS_MD."
    EXIT_CODE=1
fi

if [[ $EXIT_CODE -eq 0 ]]; then
    echo "All agent entrypoints are valid."
else
    echo "Validation failed."
fi

(( EXIT_CODE == 0 )) || false
