#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CANONICAL_REPOSITORY="acg-box/rsnap"
CANONICAL_FEED_URL="https://github.com/${CANONICAL_REPOSITORY}/releases/latest/download/appcast.xml"
ARCHIVE_NAME="rsnap-aarch64-apple-darwin.zip"
APPCAST_NAME="appcast.xml"
CHECKSUM_NAME="${ARCHIVE_NAME}.sha256"
EXPECTED_SPARKLE_VERSION="2.10.1"
PUBLIC_KEY_FILE="$ROOT_DIR/scripts/release/sparkle-public-ed-key.txt"

required_values=(
	RSNAP_RELEASE_VERSION
	RSNAP_RELEASE_TAG
	RSNAP_SPARKLE_VERSION
	ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_BASE64
	ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_PASSWORD
	ACG_MACOS_NOTARY_API_KEY_ID
	ACG_MACOS_NOTARY_API_ISSUER_ID
	ACG_MACOS_NOTARY_API_PRIVATE_KEY_P8
	RSNAP_SPARKLE_PRIVATE_ED_KEY
)
for required_value in "${required_values[@]}"; do
	if [[ -z "${!required_value:-}" ]]; then
		echo "error: missing required release value: $required_value" >&2
		exit 1
	fi
done
if [[ -n "${SPARKLE_PRIVATE_ED_KEY:-}" ]]; then
	echo "error: generic SPARKLE_PRIVATE_ED_KEY is forbidden for Rsnap releases" >&2
	exit 1
fi
if [[ ! "$RSNAP_RELEASE_VERSION" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
	echo "error: release version must be stable semantic version" >&2
	exit 1
fi
if [[ "$RSNAP_RELEASE_TAG" != "v$RSNAP_RELEASE_VERSION" ]]; then
	echo "error: release tag and version do not match" >&2
	exit 1
fi
if [[ "$RSNAP_SPARKLE_VERSION" != "$EXPECTED_SPARKLE_VERSION" ]]; then
	echo "error: release Sparkle version must be $EXPECTED_SPARKLE_VERSION" >&2
	exit 1
fi
# Keep secrets in non-exported shell variables. Build tools receive only public release metadata.
certificate_p12_base64="$ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_BASE64"
certificate_password="$ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_PASSWORD"
notary_key_id="$ACG_MACOS_NOTARY_API_KEY_ID"
notary_issuer="$ACG_MACOS_NOTARY_API_ISSUER_ID"
notary_key="$ACG_MACOS_NOTARY_API_PRIVATE_KEY_P8"
sparkle_private_key="$RSNAP_SPARKLE_PRIVATE_ED_KEY"
release_version="$RSNAP_RELEASE_VERSION"
release_tag="$RSNAP_RELEASE_TAG"
sparkle_version="$RSNAP_SPARKLE_VERSION"
unset \
	ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_BASE64 \
	ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_PASSWORD \
	ACG_MACOS_NOTARY_API_KEY_ID \
	ACG_MACOS_NOTARY_API_ISSUER_ID \
	ACG_MACOS_NOTARY_API_PRIVATE_KEY_P8 \
	RSNAP_SPARKLE_PRIVATE_ED_KEY

uname_bin="${RSNAP_UNAME_BIN:-/usr/bin/uname}"
if [[ "${RUNNER_ARCH:-}" != "ARM64" || "$("$uname_bin" -m)" != "arm64" ]]; then
	echo "error: Rsnap release packaging requires the macos-26 ARM64 runner" >&2
	exit 1
fi
if [[ -z "${RUNNER_TEMP:-}" || ! -d "$RUNNER_TEMP" ]]; then
	echo "error: RUNNER_TEMP must name an existing directory" >&2
	exit 1
fi
if [[ ! -f "$PUBLIC_KEY_FILE" ]]; then
	echo "error: Sparkle public key file does not exist" >&2
	exit 1
fi

security_bin="${RSNAP_SECURITY_BIN:-/usr/bin/security}"
codesign_bin="${RSNAP_CODESIGN_BIN:-/usr/bin/codesign}"
ditto_bin="${RSNAP_DITTO_BIN:-/usr/bin/ditto}"
plutil_bin="${RSNAP_PLUTIL_BIN:-/usr/bin/plutil}"
shasum_bin="${RSNAP_SHASUM_BIN:-/usr/bin/shasum}"
base64_bin="${RSNAP_BASE64_BIN:-/usr/bin/base64}"
openssl_bin="${RSNAP_OPENSSL_BIN:-$(command -v openssl || true)}"
xcrun_bin="${RSNAP_XCRUN_BIN:-/usr/bin/xcrun}"
spctl_bin="${RSNAP_SPCTL_BIN:-/usr/sbin/spctl}"
sign_script="${RSNAP_SIGN_APP_BIN:-$ROOT_DIR/scripts/release/sign-macos-app.sh}"
key_verifier="${RSNAP_VERIFY_SPARKLE_KEY_BIN:-$ROOT_DIR/scripts/release/verify-sparkle-key.swift}"
appcast_script="${RSNAP_APPCAST_BIN:-$ROOT_DIR/scripts/release/sparkle-appcast.py}"
artifact_validator="${RSNAP_ARTIFACT_VALIDATOR_BIN:-$ROOT_DIR/scripts/release/validate-release-artifacts.py}"
for executable in \
	"$security_bin" \
	"$uname_bin" \
	"$codesign_bin" \
	"$ditto_bin" \
	"$plutil_bin" \
	"$shasum_bin" \
	"$base64_bin" \
	"$openssl_bin" \
	"$xcrun_bin" \
	"$spctl_bin" \
	"$sign_script" \
	"$key_verifier" \
	"$appcast_script" \
	"$artifact_validator"; do
	if [[ ! -x "$executable" ]]; then
		echo "error: required release tool is not executable: $executable" >&2
		exit 1
	fi
done

sparkle_public_key="$(tr -d '\r\n' <"$PUBLIC_KEY_FILE")"

output_dir="${RSNAP_RELEASE_OUTPUT_DIR:-$ROOT_DIR/dist}"
mkdir -p "$output_dir"
for output_name in "$ARCHIVE_NAME" "$APPCAST_NAME" "$CHECKSUM_NAME"; do
	if [[ -e "$output_dir/$output_name" || -L "$output_dir/$output_name" ]]; then
		echo "error: release output already exists: $output_dir/$output_name" >&2
		exit 1
	fi
done
stage_dir="${RSNAP_NATIVE_HOST_STAGE_DIR:?missing credential-free build directory}"
umask 077
work_root="$(mktemp -d "$RUNNER_TEMP/rsnap-release.XXXXXX")"
certificate_path="$work_root/developer-id.p12"
keychain_path="$work_root/release.keychain-db"
archive_path="$work_root/$ARCHIVE_NAME"
appcast_path="$work_root/$APPCAST_NAME"
checksum_path="$work_root/$CHECKSUM_NAME"
keychain_created=0
original_list=""
original_default=""
package_complete=0
archive_landed=0
appcast_landed=0
checksum_landed=0

keychain_paths() {
	"$security_bin" "$1" -d user | sed -E 's/^[[:space:]]*"//; s/"[[:space:]]*$//'
}

cleanup() {
	rm -f "$certificate_path" "$work_root/notary.p8"
	if [[ "$keychain_created" == "1" ]]; then
		local restored=()
		local path
		while IFS= read -r path; do
			restored+=("$path")
		done <<<"$original_list"
		if ! "$security_bin" list-keychains -d user -s "${restored[@]}" ||
			! "$security_bin" default-keychain -d user -s "$original_default" ||
			[[ "$(keychain_paths list-keychains)" != "$original_list" ||
				"$(keychain_paths default-keychain)" != "$original_default" ]]; then
			echo "error: could not restore original user keychains" >&2
			exit 1
		fi
		"$security_bin" delete-keychain "$keychain_path"
	fi
	if [[ "$work_root" == "$RUNNER_TEMP"/rsnap-release.* && -d "$work_root" ]]; then
		rm -rf "$work_root" || true
	fi
	if [[ "$package_complete" != "1" ]]; then
		if [[ "$archive_landed" == "1" ]]; then
			rm -f "$output_dir/$ARCHIVE_NAME" || true
		fi
		if [[ "$appcast_landed" == "1" ]]; then
			rm -f "$output_dir/$APPCAST_NAME" || true
		fi
		if [[ "$checksum_landed" == "1" ]]; then
			rm -f "$output_dir/$CHECKSUM_NAME" || true
		fi
	fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

app_path="$stage_dir/Rsnap.app"
"$artifact_validator" \
	--app "$app_path" \
	--repository "$CANONICAL_REPOSITORY" \
	--sparkle-version "$sparkle_version" \
	--tag "$release_tag" \
	--version "$release_version"
if [[ "$("$plutil_bin" -extract SUPublicEDKey raw "$app_path/Contents/Info.plist")" != "$sparkle_public_key" ]]; then
	echo "error: staged Sparkle public key changed during the build" >&2
	exit 1
fi
printf '%s\n' "$sparkle_private_key" | "$key_verifier" "$sparkle_public_key"

# Credentials are written only after the build and unsigned artifact checks succeed.
printf '%s' "$certificate_p12_base64" | "$base64_bin" -D >"$certificate_path"
if [[ ! -s "$certificate_path" ]]; then
	echo "error: decoded Developer ID certificate is empty" >&2
	exit 1
fi
keychain_password="$("$openssl_bin" rand -hex 24)"
original_list="$(keychain_paths list-keychains)"
original_default="$(keychain_paths default-keychain)"
[[ -n "$original_list" && -n "$original_default" ]]
"$security_bin" create-keychain -p "$keychain_password" "$keychain_path"
keychain_created=1
"$security_bin" set-keychain-settings -lut 21600 "$keychain_path"
"$security_bin" unlock-keychain -p "$keychain_password" "$keychain_path"
"$security_bin" import "$certificate_path" \
	-k "$keychain_path" \
	-P "$certificate_password" \
	-T "$codesign_bin" \
	-T "$security_bin"
rm -f "$certificate_path"
"$security_bin" list-keychains -d user -s "$keychain_path"
"$security_bin" default-keychain -d user -s "$keychain_path"
"$security_bin" set-key-partition-list \
	-S apple-tool:,apple: \
	-s \
	-k "$keychain_password" \
	"$keychain_path"

identity_list="$("$security_bin" find-identity -v -p codesigning "$keychain_path")"
signing_identity="$(sed -En 's/^[[:space:]]*[0-9]+\) [0-9A-Fa-f]{40} "([^"]+)"$/\1/p' <<<"$identity_list")"
if ! grep -Eq '^[[:space:]]*1 valid identities found$' <<<"$identity_list" ||
	[[ -z "$signing_identity" || "$signing_identity" == *$'\n'* ]]; then
	echo "error: expected one valid signing identity in the release keychain" >&2
	exit 1
fi

RSNAP_CODESIGN_BIN="$codesign_bin" \
	"$sign_script" \
	--app "$app_path" \
	--identity "$signing_identity" \
	--keychain "$keychain_path" \
	--mode release
"$codesign_bin" --verify --deep --strict --verbose=4 "$app_path"

upload_path="$work_root/notarization.zip"
"$ditto_bin" -c -k --sequesterRsrc --keepParent "$app_path" "$upload_path"
printf '%s\n' "$notary_key" >"$work_root/notary.p8"
"$ROOT_DIR/scripts/release/notarize-macos.py" "$xcrun_bin" "$upload_path" \
	"$work_root/notary.p8" "$notary_key_id" "$notary_issuer"
rm -f "$work_root/notary.p8"
"$xcrun_bin" stapler staple "$app_path"

verify_distribution() {
	"$xcrun_bin" stapler validate "$1"
	"$codesign_bin" --verify --deep --strict --verbose=2 "$1"
	"$spctl_bin" --assess --type execute --verbose=4 "$1"
}
verify_distribution "$app_path"

"$ditto_bin" -c -k --sequesterRsrc --keepParent "$app_path" "$archive_path"
if [[ ! -s "$archive_path" ]]; then
	echo "error: final release archive was not created" >&2
	exit 1
fi
archive_args=(--archive "$archive_path" --repository "$CANONICAL_REPOSITORY"
	--sparkle-version "$sparkle_version" --tag "$release_tag" --version "$release_version")
"$artifact_validator" "${archive_args[@]}"
"$ditto_bin" -x -k "$archive_path" "$work_root/extracted"
verify_distribution "$work_root/extracted/Rsnap.app"
RSNAP_SPARKLE_PRIVATE_ED_KEY="$sparkle_private_key" \
	"$appcast_script" \
	--archive "$archive_path" \
	--appcast "$appcast_path" \
	--version "$release_version" \
	--tag "$release_tag"
archive_sha256="$("$shasum_bin" -a 256 "$archive_path" | awk '{print $1}')"
printf '%s  %s\n' "$archive_sha256" "$ARCHIVE_NAME" >"$checksum_path"

"$artifact_validator" \
	--archive "$archive_path" \
	--appcast "$appcast_path" \
	--checksum "$checksum_path" \
	--repository "$CANONICAL_REPOSITORY" \
	--sparkle-version "$sparkle_version" \
	--tag "$release_tag" \
	--version "$release_version"

mv "$archive_path" "$output_dir/$ARCHIVE_NAME"
archive_landed=1
mv "$appcast_path" "$output_dir/$APPCAST_NAME"
appcast_landed=1
mv "$checksum_path" "$output_dir/$CHECKSUM_NAME"
checksum_landed=1
package_complete=1
printf 'Prepared signed release assets:\n  %s\n  %s\n  %s\n' \
	"$output_dir/$ARCHIVE_NAME" \
	"$output_dir/$APPCAST_NAME" \
	"$output_dir/$CHECKSUM_NAME"
