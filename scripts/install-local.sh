#!/usr/bin/env bash
set -euo pipefail

APP_ID="io.github.kaptanoguz.iskele"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

BIN_DIR="${XDG_BIN_HOME:-${HOME}/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}"
APPS_DIR="${DATA_DIR}/applications"
ICON_ROOT="${DATA_DIR}/icons/hicolor"
ICON_DIR="${ICON_ROOT}/scalable/apps"

BIN_DEST="${BIN_DIR}/iskele"
DESKTOP_DEST="${APPS_DIR}/${APP_ID}.desktop"
ICON_DEST="${ICON_DIR}/${APP_ID}.svg"
PNG_SIZES=(48 128 256)

NO_BUILD=0
UNINSTALL=0

for arg in "$@"; do
    case "${arg}" in
        --no-build)
            NO_BUILD=1
            ;;
        --uninstall)
            UNINSTALL=1
            ;;
        -h|--help)
            cat <<'EOF'
Usage: ./scripts/install-local.sh [OPTIONS]

Install or uninstall İskele for the current user so it appears in the
application menu with its icon and quick actions.

Options:
  --no-build    Skip running `cargo build --release -p iskele-app`
  --uninstall   Remove the installed binary, icon, and desktop entry
  -h, --help    Show this help message
EOF
            exit 0
            ;;
        *)
            echo "Unknown option: ${arg}" >&2
            exit 2
            ;;
    esac
done

refresh_caches() {
    if command -v update-desktop-database >/dev/null 2>&1 && [[ -d "${APPS_DIR}" ]]; then
        update-desktop-database "${APPS_DIR}" >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1 && [[ -d "${ICON_ROOT}" ]]; then
        gtk-update-icon-cache -f -t "${ICON_ROOT}" >/dev/null 2>&1 || true
    fi
}

if [[ "${UNINSTALL}" -eq 1 ]]; then
    rm -f "${BIN_DEST}" "${DESKTOP_DEST}" "${ICON_DEST}"
    for size in "${PNG_SIZES[@]}"; do
        rm -f "${ICON_ROOT}/${size}x${size}/apps/${APP_ID}.png"
    done
    refresh_caches
    echo "İskele kaldırıldı."
    exit 0
fi

if [[ "${NO_BUILD}" -eq 0 ]]; then
    cargo build --release -p iskele-app --manifest-path "${REPO_ROOT}/Cargo.toml"
fi

BIN_SRC="${REPO_ROOT}/target/release/iskele"
if [[ ! -x "${BIN_SRC}" ]]; then
    echo "Release binary not found at ${BIN_SRC}. Run without --no-build." >&2
    exit 1
fi

install -Dm755 "${BIN_SRC}" "${BIN_DEST}"
install -Dm644 "${REPO_ROOT}/assets/${APP_ID}.svg" "${ICON_DEST}"

DESKTOP_ICON="${ICON_DEST}"
if command -v rsvg-convert >/dev/null 2>&1; then
    for size in "${PNG_SIZES[@]}"; do
        png_dest="${ICON_ROOT}/${size}x${size}/apps/${APP_ID}.png"
        mkdir -p "$(dirname "${png_dest}")"
        rsvg-convert -w "${size}" -h "${size}" "${REPO_ROOT}/assets/${APP_ID}.svg" -o "${png_dest}"
        chmod 644 "${png_dest}"
    done
    DESKTOP_ICON="${ICON_ROOT}/256x256/apps/${APP_ID}.png"
fi

mkdir -p "${APPS_DIR}"
sed -e "s|^Exec=iskele|Exec=${BIN_DEST}|" \
    -e "s|^Icon=.*|Icon=${DESKTOP_ICON}|" \
    "${REPO_ROOT}/assets/${APP_ID}.desktop" > "${DESKTOP_DEST}"
chmod 644 "${DESKTOP_DEST}"

if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "${DESKTOP_DEST}"
fi

refresh_caches

echo "İskele başarıyla kuruldu:"
echo "  Uygulama : ${BIN_DEST}"
echo "  Simge    : ${ICON_DEST}"
echo "  Menü     : ${DESKTOP_DEST}"
