#!/usr/bin/env bash
# Gate 4 PE32+ release audit for notchi-win.exe and notchi-hook.exe (ADR-008 / ADR-002B).
# Usage: scripts/check_pe.sh [path/to/notchi-win.exe] [path/to/notchi-hook.exe]
# Optional env: OBJDUMP=x86_64-w64-mingw32-objdump

set -euo pipefail

WIN_EXE="${1:-target/x86_64-pc-windows-gnu/release/notchi-win.exe}"
HOOK_EXE="${2:-target/x86_64-pc-windows-gnu/release/notchi-hook.exe}"

MAX_WIN_BYTES=$((12 * 1024 * 1024))
MAX_HOOK_BYTES=$((1 * 1024 * 1024))
MAX_COMBINED_BYTES=$((12 * 1024 * 1024 + 512 * 1024))
REQUIRED_DLL_CHARS=$((0x0160)) # HIGH_ENTROPY_VA (0x20) | DYNAMIC_BASE (0x40) | NX_COMPAT (0x100)

OBJDUMP_BIN="${OBJDUMP:-x86_64-w64-mingw32-objdump}"
if ! command -v "$OBJDUMP_BIN" >/dev/null 2>&1; then
  echo "ERROR: objdump tool not found: $OBJDUMP_BIN" >&2
  exit 1
fi

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

file_size_bytes() {
  local path="$1"
  if stat -c '%s' "$path" >/dev/null 2>&1; then
    stat -c '%s' "$path"
  else
    wc -c < "$path" | tr -d '[:space:]'
  fi
}

is_denied_dll_global() {
  local dll="$1"
  case "$dll" in
    libwinpthread-1.dll|\
    libgcc_s_seh-1.dll|\
    libstdc++-6.dll|\
    webview2loader.dll|\
    libssl-*.dll|\
    libcrypto-*.dll|\
    sqlite3.dll|\
    vcruntime*.dll|\
    msvcp*.dll)
      return 0
      ;;
  esac
  return 1
}

is_denied_dll_hook() {
  local dll="$1"
  case "$dll" in
    d2d1.dll|\
    d3d11.dll|\
    dcomp.dll|\
    dwrite.dll|\
    dwmapi.dll|\
    dxgi.dll|\
    gdi32.dll|\
    user32.dll|\
    shell32.dll|\
    shcore.dll|\
    propsys.dll|\
    ole32.dll|\
    oleaut32.dll|\
    combase.dll|\
    crypt32.dll|\
    winmm.dll|\
    winsqlite3.dll)
      return 0
      ;;
  esac
  return 1
}

is_allowed_system32_dll() {
  local dll="$1"
  case "$dll" in
    dcomp.dll|\
    combase.dll|\
    ws2_32.dll|\
    crypt32.dll|\
    winmm.dll|\
    d3d11.dll|\
    d2d1.dll|\
    dwrite.dll|\
    dwmapi.dll|\
    dxgi.dll|\
    ole32.dll|\
    oleaut32.dll|\
    shell32.dll|\
    shcore.dll|\
    propsys.dll|\
    user32.dll|\
    gdi32.dll|\
    advapi32.dll|\
    kernel32.dll|\
    ntdll.dll|\
    msvcrt.dll|\
    ucrtbase.dll|\
    bcrypt.dll|\
    bcryptprimitives.dll|\
    winsqlite3.dll)
      return 0
      ;;
    api-ms-win-core-winrt-*.dll|\
    api-ms-win-core-synch-*.dll|\
    api-ms-win-*.dll|\
    ext-ms-win-*.dll)
      if [[ "$dll" =~ ^(api|ext)-ms-win-[a-z0-9-]+\.dll$ ]]; then
        return 0
      fi
      return 1
      ;;
  esac
  return 1
}

audit_pe() {
  local role="$1"
  local path="$2"
  local expected_subsys="$3"
  local max_bytes="$4"

  echo "=== Auditing $role: $path ==="
  [[ -f "$path" ]] || fail "$role binary not found: $path"

  local size_bytes
  size_bytes="$(file_size_bytes "$path")"
  [[ "$size_bytes" -gt 0 ]] || fail "$role binary is empty: $path"
  if [[ "$size_bytes" -ge "$max_bytes" ]]; then
    fail "$role size ${size_bytes} bytes exceeds limit (< ${max_bytes} bytes)"
  fi
  echo "  size: ${size_bytes} bytes (limit < ${max_bytes})"

  local pe_info sec_info
  pe_info="$("$OBJDUMP_BIN" -p "$path")" || fail "$OBJDUMP_BIN -p failed on $path"
  sec_info="$("$OBJDUMP_BIN" -h "$path")" || fail "$OBJDUMP_BIN -h failed on $path"

  # Verify PE32+ (Magic 020b)
  if ! grep -Eq '^[[:space:]]*Magic[[:space:]]+020b[[:space:]]*\(PE32\+\)' <<<"$pe_info"; then
    fail "$role is not PE32+ (expected Magic 020b)"
  fi
  echo "  format: PE32+ (020b)"

  # Verify Subsystem (2 = GUI, 3 = CUI)
  local expected_hex
  printf -v expected_hex '%08x' "$expected_subsys"
  if ! grep -Eq "^[[:space:]]*Subsystem[[:space:]]+${expected_hex}[[:space:]]" <<<"$pe_info"; then
    local actual_subsys
    actual_subsys="$(grep -E '^[[:space:]]*Subsystem[[:space:]]+' <<<"$pe_info" | head -n 1 || true)"
    fail "$role Subsystem mismatch: expected ${expected_hex} (${expected_subsys}), got: ${actual_subsys}"
  fi
  echo "  subsystem: ${expected_subsys} (0x${expected_hex})"

  # Verify DllCharacteristics includes 0x0160 (HIGH_ENTROPY_VA | DYNAMIC_BASE | NX_COMPAT)
  local dll_chars_hex
  dll_chars_hex="$(awk '/^[[:space:]]*DllCharacteristics[[:space:]]+/ { print $2; exit }' <<<"$pe_info")"
  [[ -n "$dll_chars_hex" ]] || fail "$role missing DllCharacteristics header"
  if [[ ! "$dll_chars_hex" =~ ^[0-9a-fA-F]+$ ]]; then
    fail "$role invalid DllCharacteristics value: $dll_chars_hex"
  fi
  local dll_chars_val=$((16#$dll_chars_hex))
  if (( (dll_chars_val & REQUIRED_DLL_CHARS) != REQUIRED_DLL_CHARS )); then
    printf -v missing_hex '0x%04x' $(( REQUIRED_DLL_CHARS & ~dll_chars_val ))
    fail "$role DllCharacteristics 0x${dll_chars_hex} missing required ASLR/DEP/HE-VA flags (missing ${missing_hex})"
  fi
  echo "  DllCharacteristics: 0x${dll_chars_hex} (0x0160 satisfied)"

  # Verify .rsrc section and non-zero Resource Directory (Data Directory Entry 2)
  if ! grep -Eq '^[[:space:]]*[0-9]+[[:space:]]+\.rsrc[[:space:]]+' <<<"$sec_info"; then
    fail "$role missing .rsrc section (VERSIONINFO/manifest required)"
  fi
  local rsrc_dir_size_hex
  rsrc_dir_size_hex="$(awk '/^Entry 2[[:space:]]+/ { print $4; exit }' <<<"$pe_info")"
  if [[ -z "$rsrc_dir_size_hex" ]] || [[ ! "$rsrc_dir_size_hex" =~ ^[0-9a-fA-F]+$ ]] || (( 16#$rsrc_dir_size_hex == 0 )); then
    fail "$role Resource Directory (Entry 2) is missing or zero-sized"
  fi
  echo "  .rsrc: present (Resource Directory size 0x${rsrc_dir_size_hex})"

  # Verify Import Directory DLL names (case-insensitive, reject empty descriptor names)
  local dll_count=0
  local empty_found=0
  local -a unique_dlls=()
  local raw_line name trimmed lower
  while IFS= read -r raw_line; do
    name="${raw_line#*DLL Name:}"
    # Trim leading/trailing whitespace including CR
    trimmed="$(printf '%s' "$name" | tr -d '\r' | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//')"
    if [[ -z "$trimmed" ]]; then
      empty_found=1
      continue
    fi
    lower="$(printf '%s' "$trimmed" | tr '[:upper:]' '[:lower:]')"
    dll_count=$((dll_count + 1))

    if is_denied_dll_global "$lower"; then
      fail "$role imports forbidden non-System32/runtime DLL: $trimmed"
    fi
    if [[ "$role" == "notchi-hook" ]] && is_denied_dll_hook "$lower"; then
      fail "$role must remain a pure-std CUI shim; forbidden GUI/COM/TLS/media DLL imported: $trimmed"
    fi
    if ! is_allowed_system32_dll "$lower"; then
      fail "$role imports non-allowlisted DLL: $trimmed"
    fi

    local seen=0
    local existing
    for existing in "${unique_dlls[@]+"${unique_dlls[@]}"}"; do
      if [[ "$existing" == "$lower" ]]; then
        seen=1
        break
      fi
    done
    if [[ "$seen" -eq 0 ]]; then
      unique_dlls+=("$lower")
    fi
  done < <(grep -E '^[[:space:]]*DLL Name:' <<<"$pe_info" || true)

  if [[ "$empty_found" -ne 0 ]]; then
    fail "$role contains an empty import descriptor DLL Name (possible raw-dylib/dlltool bug)"
  fi
  if [[ "$dll_count" -eq 0 ]]; then
    fail "$role has zero parsed DLL Name entries in Import Directory"
  fi

  # Double-check non-null import descriptor table headers inside "The Import Tables"
  # don't outnumber valid DLL Name entries (excluding the all-zero PE sentinel row).
  local table_count
  table_count="$(awk '
    /^The Import Tables/ { in_imp = 1; next }
    in_imp && /^(The |PE File )/ { in_imp = 0 }
    in_imp && NF == 6 &&
      $1 ~ /^[0-9a-fA-F]+$/ && $2 ~ /^[0-9a-fA-F]+$/ && $3 ~ /^[0-9a-fA-F]+$/ &&
      $4 ~ /^[0-9a-fA-F]+$/ && $5 ~ /^[0-9a-fA-F]+$/ && $6 ~ /^[0-9a-fA-F]+$/ &&
      !($2 == "00000000" && $3 == "00000000" && $4 == "00000000" && $5 == "00000000" && $6 == "00000000") {
        c++
      }
    END { print c + 0 }
  ' <<<"$pe_info")"
  if [[ "$table_count" -ne "$dll_count" ]]; then
    fail "$role non-null import descriptor count (${table_count}) != valid DLL Name count (${dll_count}); possible empty/corrupt descriptor"
  fi
  echo "  imports (${table_count} descriptors, ${#unique_dlls[@]} unique):"
  printf '%s\n' "${unique_dlls[@]}" | sort | sed 's/^/    - /'
  echo "  PASS: $role"
}

audit_pe "notchi-win" "$WIN_EXE" 2 "$MAX_WIN_BYTES"
audit_pe "notchi-hook" "$HOOK_EXE" 3 "$MAX_HOOK_BYTES"

win_size="$(file_size_bytes "$WIN_EXE")"
hook_size="$(file_size_bytes "$HOOK_EXE")"
combined_size=$((win_size + hook_size))
if [[ "$combined_size" -ge "$MAX_COMBINED_BYTES" ]]; then
  fail "combined size ${combined_size} bytes exceeds limit (< ${MAX_COMBINED_BYTES} bytes)"
fi
echo "=== Combined size: ${combined_size} bytes (limit < ${MAX_COMBINED_BYTES}) ==="
echo "PASS: Gate 4 PE32+ audit succeeded for both binaries."
