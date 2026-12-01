#!/usr/bin/env bash
# Disposable GitHub-hosted runner only; no school account or persistent host changes.
set -euo pipefail
api="${1:?Android API required}"
page_size="${2:-4096}"
# Recent cmdline-tools and emulator releases disagree on defaults: explicitly
# give both tools the same disposable AVD root.
export ANDROID_USER_HOME="${RUNNER_TEMP:?GitHub runner required}/swu-android-user"
export ANDROID_EMULATOR_HOME="$ANDROID_USER_HOME"
export ANDROID_AVD_HOME="$ANDROID_USER_HOME/avd"
mkdir -p "$ANDROID_AVD_HOME"
case "$api:$page_size" in
  24:4096) image="system-images;android-24;default;x86_64"; memory_mb=1536; cores=2 ;;
  35:4096) image="system-images;android-35;google_apis;x86_64"; memory_mb=4096; cores=4 ;;
  35:16384) image="system-images;android-35;google_apis_ps16k;x86_64"; memory_mb=6144; cores=4 ;;
  *) echo 'Unsupported feasibility API' >&2; exit 1 ;;
esac
case "$EXPERIMENT_IMAGE" in
  play35) image="system-images;android-35;google_apis_playstore_ps16k;x86_64"; guest_api=35 ;;
  api36) image="system-images;android-36;google_apis_ps16k;x86_64"; guest_api=36 ;;
esac
"$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --install "$image" emulator platform-tools </dev/null
printf 'no\n' | "$ANDROID_HOME/cmdline-tools/latest/bin/avdmanager" create avd -n swu-feasibility --force -k "$image" -p "$ANDROID_AVD_HOME/swu-feasibility.avd"
# Recent x86_64 Android guests are unreliable under pure software emulation.
# Grant only this already-administrative test user access inside the disposable
# GitHub VM. Refuse self-hosted machines and never use world-writable modes.
[[ "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]
[[ -c /dev/kvm && ! -L /dev/kvm ]]
sudo chown "$(id -u):$(id -g)" /dev/kvm
sudo chmod 0600 /dev/kvm
[[ -r /dev/kvm && -w /dev/kvm ]]
accel=on
mkdir -p android/evidence
printf 'api=%s\nabi=x86_64\nacceleration=%s\nexpected_page_size=%s\nmemory_mb=%s\ncores=%s\n' \
  "$api" "$accel" "$page_size" "$memory_mb" "$cores" > android/evidence/emulator.txt
stat -c 'kvm_mode=%a kvm_uid=%u kvm_gid=%g' /dev/kvm >> android/evidence/emulator.txt
# The 16 KB Google image exceeds the emulator's default 2560 MB during startup:
# lowmemorykiller can kill even the foreground instrumentation process.
display_args=()
if [[ "$api:$page_size" == 35:4096 ]]; then
  # screencap captures the native framebuffer, even when wm size scales the app.
  # Boot SystemUI at the capture density. A post-boot 160 -> 400 dpi override
  # made an existing notification icon overlap the clock in portrait captures.
  config="$ANDROID_AVD_HOME/swu-feasibility.avd/config.ini"
  sed -i '/^hw\.lcd\.density[[:space:]]*=/d' "$config"
  printf '\nhw.lcd.density=400\n' >> "$config"
  display_args=(-skin 1080x2400)
fi
"$ANDROID_HOME/emulator/emulator" -avd swu-feasibility -no-window -no-audio "${display_args[@]}" \
  -no-boot-anim -no-snapshot -no-metrics -gpu swiftshader_indirect -accel "$accel" \
  -memory "$memory_mb" -cores "$cores" \
  > android/evidence/emulator.log 2>&1 &
emulator_pid=$!
cleanup() {
  # Disposable emulator only, with no credentials or school responses. Preserve
  # startup/crash evidence even if instrumentation never reaches the first test.
  timeout --kill-after=5s 30s adb logcat -d -b crash > android/evidence/android-crash.log 2>&1 || true
  timeout --kill-after=5s 30s adb logcat -d -b all -v threadtime > android/evidence/system-logcat.txt 2>&1 || true
  timeout --kill-after=5s 30s adb logcat -d -s AndroidRuntime:E python.stderr:E > android/evidence/runtime-errors.log 2>&1 || true
  timeout --kill-after=5s 10s adb emu kill >/dev/null 2>&1 || true
  kill "$emulator_pid" 2>/dev/null || true
}
trap cleanup EXIT
ready=false
for _ in $(seq 1 180); do
  if [[ "$(timeout --kill-after=2s 5s adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]]; then
    ready=true
    break
  fi
  kill -0 "$emulator_pid" 2>/dev/null || { tail -60 android/evidence/emulator.log; exit 1; }
  sleep 5
done
[[ "$ready" == true ]] || { echo 'Emulator boot timed out'; exit 1; }
adb shell input keyevent 82
adb shell getprop ro.build.version.sdk >> android/evidence/emulator.txt
adb shell getprop ro.product.cpu.abi >> android/evidence/emulator.txt
# Android 7's shell has no getconf. This is metadata, not a pass/fail check.
if ! adb shell getconf PAGE_SIZE >> android/evidence/emulator.txt 2>/dev/null; then
  adb shell cat /proc/self/smaps 2>/dev/null \
    | awk '!found && /KernelPageSize:/ {print $2 * 1024; found=1} END {if (!found) exit 1}' \
    >> android/evidence/emulator.txt || echo 'page_size=not_reported' >> android/evidence/emulator.txt
fi
if [[ "$api" == 35 ]]; then
  actual_page_size="$(adb shell getconf PAGE_SIZE | tr -d '\r')"
  [[ "$actual_page_size" == "$page_size" ]] || { echo 'Device page size does not match test matrix'; exit 1; }
fi
# These exact APKs were downloaded from the package job, not rebuilt here.
[[ "$(cat android/evidence/commit.txt)" == 1f069038e3d4c2ce34136f1523308af72cf8390d ]]
git diff --exit-code 1f069038e3d4c2ce34136f1523308af72cf8390d HEAD -- android/app src
(cd android && sha256sum -c evidence/SHA256SUMS)
apk=android/app/build/outputs/apk/debug/app-debug.apk
tests=android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
app_id=io.github.maximorabyte.swucheckin.feasibility
# One representative device captures all responsive variants using synthetic debug data.
if [[ "$api:$page_size" == 35:4096 ]]; then
  adb shell wm density > android/evidence/preview-display-density.txt
  grep -q 'Physical density: 400' android/evidence/preview-display-density.txt
  timeout --verbose --kill-after=5s 120s adb install "$apk"
  python3 -m venv "$RUNNER_TEMP/swu-preview-env"
  "$RUNNER_TEMP/swu-preview-env/bin/python" -m pip install --disable-pip-version-check Pillow==13.0.0
  "$RUNNER_TEMP/swu-preview-env/bin/python" scripts/android/capture_design_previews.py \
    --serial "$(adb get-serialno)" --output android/evidence/design-previews
  # Only keep notification/icon identifiers from this disposable emulator.
  adb shell dumpsys notification | grep -E 'NotificationRecord\(|smallIcon=|mSmallIcon=|^[[:space:]]+icon=Icon' \
    > android/evidence/preview-notification-icons.txt || true
  # Give the installation lifecycle tests a genuinely fresh app after the preview.
  timeout --verbose --kill-after=5s 120s adb uninstall "$app_id"
fi

# Measure a genuinely app-free control period on the same freshly booted guest.
env_info=android/evidence/trial.txt
lscpu | grep -E 'Vendor ID:|Model name:|^CPU\(s\):' > "$env_info"
cat "$ANDROID_HOME/${image//;/\/}/source.properties" >> "$env_info"
adb shell getprop ro.build.fingerprint >> "$env_info"
[[ "$(adb shell getprop ro.build.version.sdk | tr -d '\r')" == "$guest_api" ]]
initial_system_pid=$(adb shell pidof system_server | tr -d '\r')
adb shell getconf _NPROCESSORS_ONLN >> "$env_info"
adb shell getconf PAGE_SIZE >> "$env_info"
packages=$(adb shell pm list packages | tr -d '\r')
if grep -qF "$app_id" <<< "$packages"; then echo 'App unexpectedly present in baseline'; exit 1; fi
echo "App and test package absent; starting control at $(date -u +%FT%TZ)" >> "$env_info"
adb shell am start -W -a android.settings.SETTINGS >> "$env_info"
sleep 90
timeout 20s adb logcat -d -b crash > android/evidence/before-install-crash.log
adb shell input keyevent KEYCODE_HOME
echo "First app install at $(date -u +%FT%TZ)" >> "$env_info"
timeout --verbose --kill-after=5s 120s adb install "$apk"
timeout --verbose --kill-after=5s 120s adb install "$tests"
run_tests() {
  adb shell am instrument -w -r "$app_id.test/androidx.test.runner.AndroidJUnitRunner" \
    | tee "android/evidence/instrumentation-$1.txt"
  python3 scripts/android/verify_instrumentation.py "android/evidence/instrumentation-$1.txt"
}
run_tests fresh-install
# Same-version replacement exercises preservation of app-private data; it is
# not a claim of a production-version migration test.
timeout --verbose --kill-after=5s 120s adb install -r "$apk"
run_tests replacement-install
adb shell pm clear "$app_id"
run_tests cleared-data
adb shell am start -n "$app_id/io.github.maximorabyte.swucheckin.MainActivity"
# A fixed delay can capture only the Android splash screen. Require the actual
# app title and both enabled controls before collecting the UI screenshot.
ui_ready=false
for _ in $(seq 1 30); do
  if adb shell uiautomator dump /data/local/tmp/swu-feasibility-ui.xml \
      > android/evidence/ui-dump.log 2>&1 && \
    adb pull /data/local/tmp/swu-feasibility-ui.xml android/evidence/feasibility-ui.xml \
      >> android/evidence/ui-dump.log 2>&1 && \
    python3 scripts/android/verify_ui.py android/evidence/feasibility-ui.xml; then
    ui_ready=true
    break
  fi
  sleep 2
done
[[ "$ui_ready" == true ]] || { echo 'Feasibility UI readiness timed out'; exit 1; }
adb exec-out screencap -p > android/evidence/feasibility-screen.png

end_pid=$(adb shell pidof system_server | tr -d '\r')
timeout 30s adb logcat -d -b crash > android/evidence/16k-validated-crash.log
python3 scripts/android/verify_emulator_health.py "$initial_system_pid" "$end_pid" android/evidence/16k-validated-crash.log
