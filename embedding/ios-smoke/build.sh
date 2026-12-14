#!/bin/sh
# Builds the iOS smoke test and runs it.
#
#   embedding/ios-smoke/build.sh sim      build for the simulator, run it there, print the report
#   embedding/ios-smoke/build.sh device   build for a connected iPhone (Apple Development signing),
#                                         install it, run it, print the report
#   embedding/ios-smoke/build.sh mac      run the same checks on this Mac (no app)
#
# Steps: the guest program is compiled to `build/bundle/smoke.gub` by the release `guion`; the Rust
# static library is built without the `jit` feature for `aarch64-apple-ios` (device) or
# `aarch64-apple-ios-sim`; XcodeGen makes the app project from `app/project.yml`; xcodebuild links
# and signs the app. The report is the JSON between GUION_SMOKE_BEGIN and GUION_SMOKE_END, written
# to `build/report-<mode>.json`.
#
# Needs: Rust with both iOS targets (`rustup target add aarch64-apple-ios aarch64-apple-ios-sim`),
# Xcode, XcodeGen, and for `device` an iPhone listed by `xcrun devicectl list devices`.
set -eu

MODE=${1:-sim}
SMOKE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO=$(CDPATH= cd -- "$SMOKE/../.." && pwd)
BUILD="$SMOKE/build"
export CARGO_TARGET_DIR="$REPO/target/ios-smoke"
# The app supports iOS 17 and later (app/project.yml); the C parts (SQLite, ring) are built for it too.
export IPHONEOS_DEPLOYMENT_TARGET=17.0
mkdir -p "$BUILD/bundle" "$BUILD/lib/iphoneos" "$BUILD/lib/iphonesimulator"

cargo build --release --locked -p guion-cli --manifest-path "$REPO/Cargo.toml" >/dev/null
"$CARGO_TARGET_DIR/release/guion" build "$SMOKE/guest" -o "$BUILD/bundle/smoke.gub" >/dev/null

report() {
  # The JSON line between the markers.
  awk '/GUION_SMOKE_END/ {on = 0} on {print} /GUION_SMOKE_BEGIN/ {on = 1}' "$1" | tr -d '\r' > "$2"
  cat "$2"
}

case "$MODE" in
  mac)
    mkdir -p "$BUILD/work-mac"
    cargo run --release --locked --manifest-path "$SMOKE/Cargo.toml" --example on_mac -- \
      "$BUILD/bundle" "$BUILD/work-mac" > "$BUILD/report-mac.json"
    cat "$BUILD/report-mac.json"
    exit 0
    ;;
  sim)
    TARGET=aarch64-apple-ios-sim
    PLATFORM=iphonesimulator
    ;;
  device)
    TARGET=aarch64-apple-ios
    PLATFORM=iphoneos
    ;;
  *)
    echo "usage: $0 sim|device|mac" >&2
    exit 2
    ;;
esac

cargo build --release --locked --manifest-path "$SMOKE/Cargo.toml" --lib --target "$TARGET"
cp "$CARGO_TARGET_DIR/$TARGET/release/libguion_ios_smoke.a" "$BUILD/lib/$PLATFORM/"
xcodegen generate --quiet --spec "$SMOKE/app/project.yml" --project "$SMOKE/app"

if [ "$MODE" = sim ]; then
  DEVICE=${GUION_SMOKE_SIMULATOR:-$(xcrun simctl list devices available | awk -F '[()]' '/iPhone/ {print $2; exit}')}
  xcrun simctl boot "$DEVICE" 2>/dev/null || true
  xcodebuild -quiet -project "$SMOKE/app/GuionSmoke.xcodeproj" -scheme GuionSmoke -configuration Release \
    -sdk iphonesimulator -destination "id=$DEVICE" -derivedDataPath "$BUILD/derived" \
    CODE_SIGNING_ALLOWED=NO build
  APP="$BUILD/derived/Build/Products/Release-iphonesimulator/GuionSmoke.app"
  xcrun simctl install "$DEVICE" "$APP"
  xcrun simctl launch --console-pty --terminate-running-process "$DEVICE" dev.guion.smoke --exit \
    > "$BUILD/console-sim.txt" 2>&1 || true
  report "$BUILD/console-sim.txt" "$BUILD/report-sim.json"
else
  DEVICE=${GUION_SMOKE_DEVICE:-$(xcrun devicectl list devices 2>/dev/null | awk '/iPhone/ && /physical/ && /available|connected/ {for (i = 1; i <= NF; i++) if ($i ~ /^[0-9A-F]{8}-/) {print $i; exit}}')}
  if [ -z "$DEVICE" ]; then
    echo "no iPhone is connected and available (xcrun devicectl list devices)" >&2
    exit 3
  fi
  xcodebuild -quiet -project "$SMOKE/app/GuionSmoke.xcodeproj" -scheme GuionSmoke -configuration Release \
    -sdk iphoneos -destination "generic/platform=iOS" -derivedDataPath "$BUILD/derived" \
    -allowProvisioningUpdates build
  APP="$BUILD/derived/Build/Products/Release-iphoneos/GuionSmoke.app"
  xcrun devicectl device install app --device "$DEVICE" "$APP" >/dev/null
  xcrun devicectl device process launch --console --terminate-existing --device "$DEVICE" \
    dev.guion.smoke --exit > "$BUILD/console-device.txt" 2>&1 || true
  report "$BUILD/console-device.txt" "$BUILD/report-device.json"
  # The machine-code generator must not be in the app.
  nm -a "$APP/GuionSmoke" 2>/dev/null | grep -ci cranelift || true
fi
