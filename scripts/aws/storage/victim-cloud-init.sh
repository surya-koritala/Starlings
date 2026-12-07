#!/bin/bash
set -euxo pipefail
# User data for the destructive-storage victim (role storage-victim). It prepares tooling only:
# scripts/storage_fault_harness.py ships and builds the exact Starlings commit, writes the
# configuration, keys and data-volume id, and drives every fault from the separate controller.
exec > /var/log/starlings-victim-setup.log 2>&1
export DEBIAN_FRONTEND=noninteractive HOME=/root
CONTROLLER_SSH_PUBKEY='@CONTROLLER_SSH_PUBKEY@'
case "$CONTROLLER_SSH_PUBKEY" in ssh-*) ;; *) echo "controller SSH public key was not rendered" >&2; exit 1 ;; esac

install -d -m 700 -o ubuntu -g ubuntu /home/ubuntu/.ssh
echo "$CONTROLLER_SSH_PUBKEY" >> /home/ubuntu/.ssh/authorized_keys
chown ubuntu:ubuntu /home/ubuntu/.ssh/authorized_keys

apt-get update -q
apt-get install -y -q build-essential pkg-config libssl-dev git curl jq python3 e2fsprogs dmsetup util-linux
apt-get install -y -q "linux-modules-extra-$(uname -r)" || true  # dm-flakey, when not in the base modules
echo dm_flakey > /etc/modules-load.d/starlings-storage.conf
modprobe dm_flakey
dmsetup targets | grep -q '^flakey'
sudo -u ubuntu -H bash -lc 'curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.97.1'

# Persistent journal: journald's "uncleanly shut down" record must survive the power cut.
mkdir -p /var/log/journal
systemd-tmpfiles --create --prefix /var/log/journal
systemctl restart systemd-journald

id starlings || useradd --system --create-home --home-dir /var/lib/starlings --shell /usr/sbin/nologin starlings
install -d -m 750 -o root -g starlings /etc/starlings
install -d -m 700 -o starlings -g starlings /etc/starlings/keys /var/lib/starlings-recovery
install -d -m 755 /srv/starlings /var/lib/starlings-victim/clean-shutdown /opt/starlings-src

# The data volume: EBS (by NVMe serial) -> dm-linear "starlings-data" -> ext4 at /srv/starlings.
# SQLite's WAL and the ext4 journal (the local journal) live on it. The harness swaps the
# dm table to dm-flakey for the torn write and force-detaches the EBS volume for device loss.
cat > /usr/local/sbin/starlings-data <<'EOF'
#!/bin/bash
set -euo pipefail
vol=$(cat /etc/starlings/data-volume)
dev=/dev/disk/by-id/nvme-Amazon_Elastic_Block_Store_${vol//-/}
name=starlings-data
mnt=/srv/starlings
assemble() {
  for _ in $(seq 1 120); do test -b "$dev" && break; sleep 1; done
  test -b "$dev"
  dmsetup info "$name" > /dev/null 2>&1 || dmsetup create "$name" --table "0 $(blockdev --getsz "$dev") linear $dev 0"
}
case "${1:-up}" in
  up)
    assemble
    mountpoint -q "$mnt" || mount -t ext4 -o defaults "/dev/mapper/$name" "$mnt"
    ;;
  reset)
    if mountpoint -q "$mnt"; then umount "$mnt"; fi
    if dmsetup info "$name" > /dev/null 2>&1; then dmsetup remove --retry "$name"; fi
    for _ in $(seq 1 120); do test -b "$dev" && break; sleep 1; done
    wipefs -a "$dev"
    assemble
    mkfs.ext4 -F -q -L starlings-data "/dev/mapper/$name"
    mount -t ext4 -o defaults "/dev/mapper/$name" "$mnt"
    install -d -m 700 -o starlings -g starlings "$mnt/data" "$mnt/backups" "$mnt/recovered"
    ;;
  *) echo "usage: starlings-data up|reset" >&2; exit 2 ;;
esac
EOF

# Temporary instance-role credentials for starlingsctl's S3 commands (it reads AWS_* only).
cat > /usr/local/sbin/starlings-s3-env <<'EOF'
#!/usr/bin/python3
import json, shlex, urllib.request
base = "http://169.254.169.254/latest"
token = urllib.request.urlopen(urllib.request.Request(
    base + "/api/token", method="PUT",
    headers={"X-aws-ec2-metadata-token-ttl-seconds": "900"}), timeout=5).read().decode()
def get(path):
    request = urllib.request.Request(base + path, headers={"X-aws-ec2-metadata-token": token})
    return urllib.request.urlopen(request, timeout=5).read().decode()
role = get("/meta-data/iam/security-credentials/").split()[0]
credentials = json.loads(get("/meta-data/iam/security-credentials/" + role))
for name, key in (("AWS_ACCESS_KEY_ID", "AccessKeyId"), ("AWS_SECRET_ACCESS_KEY", "SecretAccessKey"),
                  ("AWS_SESSION_TOKEN", "Token")):
    print(f"export {name}={shlex.quote(credentials[key])}")
EOF

# Written only by an orderly shutdown; its absence for a boot id is the negative record.
cat > /usr/local/sbin/starlings-clean-shutdown-mark <<'EOF'
#!/bin/sh
id=$(cat /proc/sys/kernel/random/boot_id)
echo "$id" > "/var/lib/starlings-victim/clean-shutdown/$id"
sync
EOF
chmod 755 /usr/local/sbin/starlings-data /usr/local/sbin/starlings-s3-env /usr/local/sbin/starlings-clean-shutdown-mark

cat > /etc/systemd/system/starlings-clean-shutdown.service <<'EOF'
[Unit]
Description=Record an orderly shutdown of this boot
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/true
ExecStop=/usr/local/sbin/starlings-clean-shutdown-mark
[Install]
WantedBy=multi-user.target
EOF

cat > /etc/systemd/system/starlings-data.service <<'EOF'
[Unit]
Description=Assemble and mount the Starlings data volume
ConditionPathExists=/etc/starlings/data-volume
After=local-fs.target
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/starlings-data up
[Install]
WantedBy=multi-user.target
EOF

cat > /etc/systemd/system/starlings.service <<'EOF'
[Unit]
Description=Starlings server on the data volume
Requires=starlings-data.service
After=starlings-data.service network-online.target
ConditionPathExists=/usr/local/bin/starlings-server
[Service]
User=starlings
Group=starlings
EnvironmentFile=/etc/starlings/server.env
ExecStart=/usr/local/bin/starlings-server 127.0.0.1:7777
Restart=no
[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --now starlings-clean-shutdown.service
touch /var/lib/starlings-victim/ready
