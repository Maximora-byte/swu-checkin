#!/usr/bin/env bash
set -euo pipefail

if [[ ${EUID} -ne 0 ]]; then
  echo "permission verification must run as root" >&2
  exit 1
fi

# DynamicUser isolates /tmp even when the transient unit does not request it.
# Keep the fixture visible at the same path inside the service mount namespace.
state_root=$(mktemp -d /run/swu-checkin-state-test.XXXXXX)
trap 'rm -rf -- "$state_root"' EXIT

chown swu-checkin:swu-checkin "$state_root"
chmod 0770 "$state_root"

printf '%s\n' '{"date":"2026-12-04","successful":true,"attempts":[{"at":"2026-12-04T21:10:05+08:00","code":1,"message":"签到成功"}]}' > "$state_root/status.json"
chown swu-checkin:swu-checkin "$state_root/status.json"
chmod 0640 "$state_root/status.json"

[[ $(stat -c %a "$state_root/status.json") == 640 ]]
[[ $(stat -c %U "$state_root/status.json") == swu-checkin ]]
[[ $(stat -c %G "$state_root/status.json") == swu-checkin ]]
echo "status_mode=0640 owner=swu-checkin group=swu-checkin"

# Match the notifier's dynamic identity and read-only view of producer state.
systemd-run --unit=swu-state-group-read-test --wait --collect --pipe --quiet \
  --property=Type=oneshot \
  --property=DynamicUser=yes \
  --property=SupplementaryGroups=swu-checkin \
  --property=ProtectSystem=strict \
  --property=PrivateTmp=true \
  --property=ReadOnlyPaths="$state_root" \
  --property=CapabilityBoundingSet= \
  /bin/sh -ec 'test -r "$1/status.json" && ! test -w "$1/status.json" && ! test -w "$1"' sh "$state_root"
echo "notifier_group_read=ok producer_state_write=denied"

systemd-run --unit=swu-state-unrelated-read-test --wait --collect --pipe --quiet \
  --property=Type=oneshot \
  --property=User=nobody \
  --property=Group=nogroup \
  --property=CapabilityBoundingSet= \
  /bin/sh -ec '! test -r "$1/status.json"' sh "$state_root"
echo "unrelated_read=denied capabilities=empty"

# RuntimeDirectory is private to the transient user and removed on unit completion.
systemd-run --unit=swu-state-marker-write-test --wait --collect --pipe --quiet \
  --property=Type=oneshot \
  --property=DynamicUser=yes \
  --property=RuntimeDirectory=swu-state-marker-write-test \
  --property=RuntimeDirectoryMode=0700 \
  --property=CapabilityBoundingSet= \
  --property=UMask=0077 \
  /bin/sh -ec 'test "$(stat -c %a "$RUNTIME_DIRECTORY")" = 700 && touch "$RUNTIME_DIRECTORY/notified-test"'
echo "private_marker_write=ok capabilities=empty"
