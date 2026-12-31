#!/usr/bin/env bash
# The steps of the async-vet GitHub Action; see action.yml. Inputs arrive as INPUT_* variables,
# never as shell text.
set -euo pipefail

action_dir=${GITHUB_ACTION_PATH:?}
# GitHub shows 10 annotations of each type per step.
max_annotations=10
# Findings listed in the job summary.
max_summary_rows=100

fail() {
    local message=${1//'%'/%25}
    message=${message//$'\r'/%0D}
    echo "::error title=async-vet::${message//$'\n'/%0A}"
    exit 2
}

want_bool() {
    case $2 in
    true | false) ;;
    *) fail "input \`$1\` must be \`true\` or \`false\`, not \`$2\`" ;;
    esac
}

output() {
    echo "$1=$2" >>"${GITHUB_OUTPUT:?}"
}

# Whether the resolved path $2 is $1 or below it.
inside() {
    [ "$2" = "$1" ] || case $2 in "$1"/*) true ;; *) false ;; esac
}

# The manifest Cargo finds from the current directory with toolchain $1, given further arguments.
locate() {
    RUSTUP_TOOLCHAIN=$1 RUSTUP_AUTO_INSTALL=0 cargo locate-project "${@:2}" --message-format plain 2>/dev/null
}

# The tool and its cache of the lint and the Dylint driver, one directory per revision.
bin=${ASYNC_VET_ACTION_DIR:-}/bin/cargo-async-vet
export ASYNC_VET_HOME=${ASYNC_VET_ACTION_DIR:-}/home

prepare() {
    if [ "${RUNNER_OS:-}" != Linux ] || [ "${RUNNER_ARCH:-}" != X64 ]; then
        fail "async-vet runs on x86_64 Linux runners only, not ${RUNNER_OS:-unknown} ${RUNNER_ARCH:-unknown}"
    fi
    if [ "${GITHUB_EVENT_NAME:-}" = pull_request_target ]; then
        fail "async-vet builds the code it checks, so don't run it on \`pull_request_target\`, which runs with the base repository's secrets and write access; use \`pull_request\`"
    fi
    command -v rustup >/dev/null || fail "async-vet needs rustup on the runner: see https://rustup.rs"
    command -v jq >/dev/null || fail "async-vet needs jq on the runner"

    case $INPUT_FAIL_ON in
    never | any) ;;
    *) fail "input \`fail-on\` must be \`never\` or \`any\`, not \`$INPUT_FAIL_ON\`" ;;
    esac
    want_bool workspace "$INPUT_WORKSPACE"
    want_bool all-targets "$INPUT_ALL_TARGETS"
    want_bool all-features "$INPUT_ALL_FEATURES"
    want_bool relax-warnings-policy "$INPUT_RELAX_WARNINGS_POLICY"
    want_bool locked "$INPUT_LOCKED"
    want_bool cache "$INPUT_CACHE"

    # The tool is built from the action's own revision, so the key covers its sources, which
    # include the lint's through the bundle's links. The driver links to the nightly by its path
    # under rustup's home. GitHub's runners name their image; elsewhere, the distribution stands
    # for the C library the tool links to.
    local os=${ImageOS:-} id
    if [ -z "$os" ]; then
        os=$(sed -n 's/^\(ID\|VERSION_ID\)=//p' /etc/os-release 2>/dev/null | tr -d '"' | paste -sd- -) || true
    fi
    id=$({
        cd "$action_dir" && find -L cargo-async-vet -name target -prune -o -type f -print0 |
            LC_ALL=C sort -z | xargs -0 sha256sum
        echo "${RUSTUP_HOME:-$HOME/.rustup}"
    } | sha256sum | cut -c1-16)
    # Without the cache, everything is built in the job's temporary directory, still one directory
    # per revision.
    if [ "$INPUT_CACHE" = false ]; then
        output dir "${RUNNER_TEMP:?}/async-vet-action/$id"
    else
        output key "async-vet-1-${os:-linux}-x64-$id"
        output dir "$HOME/.cache/async-vet-action/$id"
    fi
}

install() {
    if [ ! -x "$bin" ]; then
        echo "::group::Install cargo-async-vet"
        rustup toolchain install 1.98.0 --profile minimal
        # From a directory of its own, so the checked project's Cargo configuration doesn't apply.
        (cd "${RUNNER_TEMP:?}" &&
            cargo +1.98.0 install --locked --path "$action_dir/cargo-async-vet" --root "$ASYNC_VET_ACTION_DIR")
        echo "::endgroup::"
    fi
    echo "::group::Set up the toolchain, the lint and the Dylint driver"
    "$bin" async-vet setup
    echo "::endgroup::"
}

check() {
    # Only a project in the repository is checked, though its build scripts can still reach
    # anything the runner can.
    local repo dir
    repo=$(realpath "${GITHUB_WORKSPACE:?}")
    case $INPUT_WORKING_DIRECTORY in
    /*) fail "input \`working-directory\` must be relative to the repository, not \`$INPUT_WORKING_DIRECTORY\`" ;;
    esac
    if ! dir=$(cd "$repo" && realpath -e -- "$INPUT_WORKING_DIRECTORY" 2>/dev/null) || [ ! -d "$dir" ]; then
        fail "working directory \`$INPUT_WORKING_DIRECTORY\` doesn't exist"
    fi
    inside "$repo" "$dir" ||
        fail "working directory \`$INPUT_WORKING_DIRECTORY\` is outside the repository"
    cd "$dir"
    # Cargo looks for the package and its workspace upward from there, past the repository if need
    # be, and either manifest can be a link. If Cargo finds none, the check reports that.
    local toolchain manifest root=
    toolchain=$("$bin" -V | sed -n 's/^toolchain //p')
    if manifest=$(locate "$toolchain"); then
        inside "$repo" "$(realpath "$manifest")" ||
            fail "the package manifest of \`$INPUT_WORKING_DIRECTORY\` is outside the repository: \`$manifest\`"
    fi
    if manifest=$(locate "$toolchain" --workspace); then
        inside "$repo" "$(realpath "$manifest")" ||
            fail "the workspace manifest of \`$INPUT_WORKING_DIRECTORY\` is outside the repository: \`$manifest\`"
        root=$(realpath "$(dirname "$manifest")")
    fi

    local args=(async-vet --fail-on "$INPUT_FAIL_ON")
    [ "$INPUT_WORKSPACE" = true ] && args+=(--workspace)
    [ "$INPUT_ALL_TARGETS" = true ] && args+=(--all-targets)
    [ -n "$INPUT_FEATURES" ] && args+=("--features=$INPUT_FEATURES")
    [ "$INPUT_ALL_FEATURES" = true ] && args+=(--all-features)
    local lint
    set -f
    for lint in $INPUT_WARN; do args+=(-W "$lint"); done
    for lint in $INPUT_ALLOW; do args+=(-A "$lint"); done
    set +f
    [ "$INPUT_RELAX_WARNINGS_POLICY" = true ] && args+=(--relax-warnings-policy)
    [ "$INPUT_LOCKED" = true ] && args+=(--locked)

    local report
    report=$(mktemp -p "${RUNNER_TEMP:?}" async-vet-report.XXXXXX.json)
    # The log shows compiler output, which could contain workflow commands, so the runner doesn't
    # read them while the check runs. Its stderr goes to stdout, so none of it comes after the
    # marker that resumes them. The binary is run directly: through rustup's `cargo` proxy, a
    # `rust-toolchain.toml` in the project would install that toolchain first.
    local token status=0
    token=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
    echo "::stop-commands::$token"
    "$bin" "${args[@]}" --report-file "$report" 2>&1 || status=$?
    printf '\n::%s::\n' "$token"

    if ! jq -e '.schema_version == 1' "$report" >/dev/null 2>&1; then
        fail "cargo async-vet exited with $status and wrote no report; see its messages above"
    fi
    output report "$report"
    output status "$(jq -r .status "$report")"
    output findings "$(jq -r .summary.findings "$report")"

    # Findings name files relative to the workspace root; annotations, relative to the repository.
    local jq_args=(-r -L "$action_dir/action" --arg repo "$repo" --arg root "$root")
    jq "${jq_args[@]}" --argjson limit "$max_annotations" \
        'include "report"; annotations($repo; $root; $limit)' "$report"
    jq "${jq_args[@]}" --argjson limit "$max_summary_rows" \
        'include "report"; summary($repo; $root; $limit)' "$report" >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
    return "$status"
}

case ${1:-} in
prepare) prepare ;;
install) install ;;
check) check ;;
*) fail "unknown step \`${1:-}\`" ;;
esac
