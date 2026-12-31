#!/usr/bin/env bash
# Tests action/report.jq on made-up reports: the annotation limits and their order, and the job
# summary's quoting and size.
set -euo pipefail
cd "$(dirname "$0")/../../action"
failed=0

# A report with $1 check errors, $2 denied findings and $3 warned ones. Messages are $4 characters
# long and call chains $5 entries.
report() {
    jq -n --argjson errors "$1" --argjson denied "$2" --argjson warned "$3" \
        --argjson size "${4:-10}" --argjson depth "${5:-2}" '
      def text($i): "message \($i) " + ("x" * $size);
      def finding($level; $i): {
        rule: "async_vet_may_block", level: $level, message: text($i), async_context: "f",
        caller: {file: "src/lib.rs", start: [$i + 1, 1], end: [$i + 1, 2]},
        operation: {name: "std::thread::sleep", caller: "f", location: null},
        chain: [range($depth) | "f\(.)"], help: []};
      {schema_version: 1, status: "error", complete: false, fail_on: "never",
       summary: {findings: ($denied + $warned), by_rule: {}, units: 1, packages: 1},
       errors: [range($errors) | {kind: "compiler", message: text(.)}],
       findings: ([range($denied) | finding("error"; .)] + [range($warned) | finding("warning"; .)])}'
}

render() {
    jq -r -L . --arg repo /repo --arg root /repo --argjson limit "$2" \
        "include \"report\"; $1(\$repo; \$root; \$limit)"
}

expect() {
    if [ "$2" = "$3" ]; then
        echo "ok: $1"
    else
        echo "FAILED: $1: $2, expected $3"
        failed=1
    fi
}

for case in "0 17 12" "2 17 12" "10 17 12" "12 17 12" "1 3 4"; do
    read -r errors denied warned <<<"$case"
    out=$(report "$errors" "$denied" "$warned" | render annotations 10)
    shown_errors=$(( errors + denied < 10 ? errors + denied : 10 ))
    shown_warnings=$(( warned < 10 ? warned : 10 ))
    expect "$case: error annotations" "$(grep -c '^::error ' <<<"$out" || true)" "$shown_errors"
    expect "$case: warning annotations" "$(grep -c '^::warning ' <<<"$out" || true)" "$shown_warnings"
    # No notice when everything is annotated.
    hidden=$(( errors + denied + warned - shown_errors - shown_warnings ))
    [ "$hidden" -gt 0 ] || hidden=
    expect "$case: not annotated" \
        "$(sed -n 's/^::notice title=async-vet::\([0-9]*\) more .*/\1/p' <<<"$out")" "$hidden"
    if [ "$errors" -gt 0 ]; then
        expect "$case: check errors first" "$(head -1 <<<"$out" | cut -c1-36)" "::error title=async-vet (compiler)::"
    fi
done

# Compiler text is quoted, so it renders literally.
out=$(report 0 0 0 | jq '.errors = [{kind: "compiler", message: "see [this](https://example.com) | `x`"}]' |
    render summary 100 | grep '^- compiler')
expect "error text is literal" "$out" "- compiler: \`see [this](https://example.com) \\| 'x'\`"

# Long errors and call chains stay under the limit of 1 MiB per step.
bytes=$(report 500 500 500 20000 2000 | render summary 100 | wc -c)
expect "summary under 1 MiB" "$(( bytes < 1000000 ))" 1

exit "$failed"
