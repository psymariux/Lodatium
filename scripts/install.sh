#!/usr/bin/env sh
set -eu

REPO="psymariux/Lodatium"
INSTALL_DIR="${LODATIUM_DIR:-./lodatium-server}"
VERSION="${LODATIUM_VERSION:-latest}"
ARCH_OVERRIDE="${LODATIUM_ARCH:-}"
RUN_INIT=1

usage() {
    cat <<EOF
Usage: install.sh [options]

Download a prebuilt Lodatium release binary, verify its SHA-256 checksum,
and initialize lodatium.toml in the target directory.

Options:
  --dir <path>       Target server directory (default: ./lodatium-server, env: LODATIUM_DIR)
  --version <tag>    Release tag to install (default: latest, env: LODATIUM_VERSION)
  --arch <arch>      Override CPU arch: X64, X64-v3, or ARM64 (env: LODATIUM_ARCH)
  --no-init          Do not run --init-settings after installing
  -h, --help         Show this help message and exit
EOF
}

die() {
    printf 'error: %s\n' "$1" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case "$1" in
        --dir)
            [ $# -ge 2 ] || die "--dir requires a path argument"
            INSTALL_DIR="$2"
            shift 2
            ;;
        --dir=*)
            INSTALL_DIR="${1#--dir=}"
            shift
            ;;
        --version)
            [ $# -ge 2 ] || die "--version requires a tag argument"
            VERSION="$2"
            shift 2
            ;;
        --version=*)
            VERSION="${1#--version=}"
            shift
            ;;
        --arch)
            [ $# -ge 2 ] || die "--arch requires an architecture (X64, X64-v3, or ARM64)"
            ARCH_OVERRIDE="$2"
            shift 2
            ;;
        --arch=*)
            ARCH_OVERRIDE="${1#--arch=}"
            shift
            ;;
        --no-init)
            RUN_INIT=0
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (use --help for usage)"
            ;;
    esac
done

command -v curl >/dev/null 2>&1 || die "curl is required"

api_get() {
    url="$1"
    if [ -n "${GITHUB_TOKEN:-}" ]; then
        curl -fsSL \
            -H "Accept: application/vnd.github+json" \
            -H "Authorization: Bearer ${GITHUB_TOKEN}" \
            -H "User-Agent: Lodatium-Installer" \
            "$url"
    else
        curl -fsSL \
            -H "Accept: application/vnd.github+json" \
            -H "User-Agent: Lodatium-Installer" \
            "$url"
    fi
}

detect_os() {
    raw_os="$(uname -s)"
    case "$raw_os" in
        Linux) printf '%s' "Linux" ;;
        Darwin) printf '%s' "macOS" ;;
        *) die "unsupported operating system: ${raw_os}" ;;
    esac
}

linux_has_x86_64_v3() {
    [ -r /proc/cpuinfo ] || return 1
    flags_line="$(awk -F: '/^flags[[:space:]]*:/ {print $2; exit}' /proc/cpuinfo)"
    [ -n "$flags_line" ] || return 1
    for flag in avx avx2 bmi1 bmi2 f16c fma abm movbe xsave; do
        case " $flags_line " in
            *" $flag "*) ;;
            *) return 1 ;;
        esac
    done
    return 0
}

detect_arch() {
    os_name="$1"
    if [ -n "$ARCH_OVERRIDE" ]; then
        case "$ARCH_OVERRIDE" in
            X64|X64-v3|ARM64) printf '%s' "$ARCH_OVERRIDE" ;;
            *) die "invalid architecture override: ${ARCH_OVERRIDE} (expected X64, X64-v3, or ARM64)" ;;
        esac
        return
    fi

    raw_arch="$(uname -m)"
    case "$os_name" in
        Linux)
            case "$raw_arch" in
                aarch64|arm64)
                    printf '%s' "ARM64"
                    ;;
                x86_64|amd64)
                    if linux_has_x86_64_v3; then
                        printf '%s' "X64-v3"
                    else
                        printf '%s' "X64"
                    fi
                    ;;
                *)
                    die "unsupported Linux architecture: ${raw_arch}"
                    ;;
            esac
            ;;
        macOS)
            case "$raw_arch" in
                arm64|aarch64)
                    printf '%s' "ARM64"
                    ;;
                x86_64)
                    arm64_capable="$(sysctl -n hw.optional.arm64 2>/dev/null || true)"
                    if [ "$arm64_capable" = "1" ]; then
                        printf '%s' "ARM64"
                    else
                        die "prebuilt macOS binaries target Apple Silicon (ARM64). On Intel Macs, build from source: cargo build --release -p lodatium"
                    fi
                    ;;
                *)
                    die "unsupported macOS architecture: ${raw_arch}"
                    ;;
            esac
            ;;
    esac
}

# Parse release JSON without jq or python3. Emits "<tag>|<asset1> <asset2> ...".
extract_release_summary() {
    awk '
        function flush_release() {
            if (tag != "" && draft != "true") {
                print tag "|" assets
            }
            tag = ""
            draft = "false"
            assets = ""
            in_assets = 0
        }
        /"tag_name"[[:space:]]*:/ && !in_assets {
            line = $0
            sub(/.*"tag_name"[[:space:]]*:[[:space:]]*"/, "", line)
            sub(/".*/, "", line)
            if (tag != "") {
                flush_release()
            }
            tag = line
            next
        }
        /"draft"[[:space:]]*:[[:space:]]*true/ && !in_assets {
            draft = "true"
            next
        }
        /"assets"[[:space:]]*:[[:space:]]*\[/ {
            in_assets = 1
            sub(/.*"assets"[[:space:]]*:[[:space:]]*\[/, "")
        }
        in_assets && /"browser_download_url"[[:space:]]*:/ {
            line = $0
            sub(/.*"browser_download_url"[[:space:]]*:[[:space:]]*"/, "", line)
            sub(/".*/, "", line)
            n = split(line, parts, "/")
            name = parts[n]
            assets = (assets == "" ? name : assets " " name)
            if ($0 ~ /\]/) {
                in_assets = 0
            }
            next
        }
        in_assets && /\]/ {
            in_assets = 0
            next
        }
        END {
            flush_release()
        }
    '
}

json_contains_asset() {
    asset_list="$1"
    target="$2"
    case " $asset_list " in
        *" $target "*) return 0 ;;
        *) return 1 ;;
    esac
}

compute_sha256() {
    file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{print $1}'
    else
        die "sha256sum or shasum is required to verify download integrity"
    fi
}

OS_NAME="$(detect_os)"
ARCH_NAME="$(detect_arch "$OS_NAME")"

if [ "$VERSION" = "latest" ]; then
    RELEASES_JSON="$(api_get "https://api.github.com/repos/${REPO}/releases?per_page=20")" \
        || die "failed to query GitHub releases for ${REPO}"
    # Normalize minified JSON onto separate lines for POSIX awk parsing.
    RELEASE_LINES="$(printf '%s' "$RELEASES_JSON" | tr ',' '\n' | extract_release_summary)"
    [ -n "$RELEASE_LINES" ] || die "no published releases found for ${REPO}"

    SELECTED_LINE="$(printf '%s\n' "$RELEASE_LINES" | awk -F'|' '$1 != "canary" && $1 != "nightly" {print; exit}')"
    if [ -z "$SELECTED_LINE" ]; then
        SELECTED_LINE="$(printf '%s\n' "$RELEASE_LINES" | awk 'NR == 1 {print; exit}')"
    fi
    TAG="$(printf '%s' "$SELECTED_LINE" | awk -F'|' '{print $1}')"
    ASSETS="$(printf '%s' "$SELECTED_LINE" | awk -F'|' '{print $2}')"
else
    TAG="$VERSION"
    ENCODED_TAG="$(printf '%s' "$TAG" | sed 's/+/%2B/g')"
    RELEASE_JSON="$(api_get "https://api.github.com/repos/${REPO}/releases/tags/${ENCODED_TAG}")" \
        || die "failed to fetch release tag ${TAG}"
    SELECTED_LINE="$(printf '%s' "$RELEASE_JSON" | tr ',' '\n' | extract_release_summary | awk 'NR == 1 {print; exit}')"
    ASSETS="$(printf '%s' "$SELECTED_LINE" | awk -F'|' '{print $2}')"
fi

[ -n "$TAG" ] || die "could not determine release tag"

ASSET_NAME="lodatium-${ARCH_NAME}-${OS_NAME}"
if ! json_contains_asset "$ASSETS" "$ASSET_NAME"; then
    if [ "$ARCH_NAME" = "X64-v3" ] && json_contains_asset "$ASSETS" "lodatium-X64-${OS_NAME}"; then
        ARCH_NAME="X64"
        ASSET_NAME="lodatium-X64-${OS_NAME}"
    else
        die "release ${TAG} does not contain ${ASSET_NAME}"
    fi
fi

ENCODED_TAG="$(printf '%s' "$TAG" | sed 's/+/%2B/g')"
BASE_URL="https://github.com/${REPO}/releases/download/${ENCODED_TAG}"

mkdir -p "$INSTALL_DIR"
TMP_BIN="$(mktemp "${INSTALL_DIR}/.lodatium.XXXXXX")"
TMP_SUM=""
cleanup() {
    rm -f "$TMP_BIN"
    if [ -n "$TMP_SUM" ]; then
        rm -f "$TMP_SUM"
    fi
}
trap cleanup EXIT INT TERM

printf 'Downloading Lodatium %s (%s)...\n' "$TAG" "$ASSET_NAME"
curl -fL --progress-bar "${BASE_URL}/${ASSET_NAME}" -o "$TMP_BIN" \
    || die "failed to download ${BASE_URL}/${ASSET_NAME}"

if json_contains_asset "$ASSETS" "checksums.sha256"; then
    TMP_SUM="$(mktemp "${INSTALL_DIR}/.checksums.XXXXXX")"
    curl -fsSL "${BASE_URL}/checksums.sha256" -o "$TMP_SUM" \
        || die "failed to download checksums.sha256"
    EXPECTED_HASH="$(awk -v name="$ASSET_NAME" '$2 == name || $2 == ("*" name) {print $1; exit}' "$TMP_SUM")"
    [ -n "$EXPECTED_HASH" ] || die "checksums.sha256 has no entry for ${ASSET_NAME}"
    ACTUAL_HASH="$(compute_sha256 "$TMP_BIN")"
    if [ "$EXPECTED_HASH" != "$ACTUAL_HASH" ]; then
        die "SHA-256 mismatch for ${ASSET_NAME}: expected ${EXPECTED_HASH}, got ${ACTUAL_HASH}"
    fi
    printf 'SHA-256 verified (%s).\n' "$ACTUAL_HASH"
else
    printf 'Warning: release %s has no checksums.sha256; skipping checksum verification.\n' "$TAG" >&2
fi

TARGET_BIN="${INSTALL_DIR}/lodatium"
chmod +x "$TMP_BIN"
mv -f "$TMP_BIN" "$TARGET_BIN"
TMP_BIN=""

if [ "$RUN_INIT" -eq 1 ] && [ ! -f "${INSTALL_DIR}/lodatium.toml" ]; then
    printf 'Initializing lodatium.toml in %s...\n' "$INSTALL_DIR"
    (cd "$INSTALL_DIR" && ./lodatium --init-settings)
fi

printf '\nInstalled Lodatium %s (%s) to %s\n' "$TAG" "$ASSET_NAME" "$TARGET_BIN"
printf 'Start the server with:\n  cd %s && ./lodatium\n' "$INSTALL_DIR"
